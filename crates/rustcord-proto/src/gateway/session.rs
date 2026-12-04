//! The gateway session as a pure state machine.
//!
//! [`Session`] performs no I/O and reads no clock. The connection driver feeds
//! it frames, timer ticks and close notifications, and carries out the
//! [`Action`]s it returns. That keeps every protocol rule testable without a
//! socket.

use std::time::{Duration, Instant};

use crate::gateway::{Event, Identify, Incoming, Opcode, Outgoing};

/// Something the connection driver must do on the session's behalf.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Send a frame on the current connection.
    Send(Outgoing),
    /// Deliver an event to the rest of the client.
    Emit(Event),
    /// Drop the current connection, if any, and open a new one. When `resume`
    /// is true, connect to `url` if given; otherwise use the default gateway.
    Reconnect { resume: bool, url: Option<String> },
    /// Stop for good; reconnecting cannot succeed.
    Fatal(FatalReason),
    /// Call [`Session::on_tick`] at this instant.
    WakeAt(Instant),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FatalReason {
    /// The token was rejected.
    AuthenticationFailed,
    InvalidShard,
    ShardingRequired,
    InvalidApiVersion,
    InvalidIntents,
    DisallowedIntents,
}

impl FatalReason {
    fn from_close_code(code: u16) -> Option<Self> {
        Some(match code {
            4004 => Self::AuthenticationFailed,
            4010 => Self::InvalidShard,
            4011 => Self::ShardingRequired,
            4012 => Self::InvalidApiVersion,
            4013 => Self::InvalidIntents,
            4014 => Self::DisallowedIntents,
            _ => return None,
        })
    }
}

/// What survives a dropped connection and allows it to be resumed.
#[derive(Clone, Debug)]
struct Resumable {
    session_id: String,
    resume_url: Option<String>,
}

/// Heartbeat bookkeeping for the current connection.
#[derive(Clone, Copy, Debug)]
struct Heartbeat {
    interval: Duration,
    next: Instant,
    awaiting_ack: bool,
}

#[derive(Debug)]
pub struct Session {
    identify: Identify,
    jitter: f64,
    /// Sequence number of the last dispatch seen in this session.
    seq: Option<u64>,
    resumable: Option<Resumable>,
    heartbeat: Option<Heartbeat>,
}

impl Session {
    pub fn new(identify: Identify) -> Self {
        Self {
            identify,
            jitter: 1.0,
            seq: None,
            resumable: None,
            heartbeat: None,
        }
    }

    /// Sets the fraction of the heartbeat interval to wait before the first
    /// heartbeat. The driver passes a random value in `0.0..=1.0`.
    pub fn with_jitter(mut self, jitter: f64) -> Self {
        self.jitter = jitter.clamp(0.0, 1.0);
        self
    }

    pub fn on_frame(&mut self, now: Instant, frame: Incoming) -> Vec<Action> {
        match frame.op {
            Opcode::Hello => self.on_hello(now, &frame),
            Opcode::HeartbeatAck => {
                if let Some(heartbeat) = &mut self.heartbeat {
                    heartbeat.awaiting_ack = false;
                }
                Vec::new()
            }
            Opcode::Heartbeat => vec![Action::Send(Outgoing::Heartbeat(self.seq))],
            Opcode::Dispatch => self.on_dispatch(frame),
            Opcode::Reconnect => vec![self.reconnect()],
            Opcode::InvalidSession => {
                if frame.d.as_bool() != Some(true) {
                    self.forget_session();
                }
                vec![self.reconnect()]
            }
            _ => Vec::new(),
        }
    }

    pub fn on_tick(&mut self, now: Instant) -> Vec<Action> {
        let Some(heartbeat) = &mut self.heartbeat else {
            return Vec::new();
        };
        if now < heartbeat.next {
            return Vec::new();
        }
        if heartbeat.awaiting_ack {
            // The connection is a zombie: the server stopped answering.
            return vec![self.reconnect()];
        }
        heartbeat.awaiting_ack = true;
        heartbeat.next = now + heartbeat.interval;
        vec![
            Action::Send(Outgoing::Heartbeat(self.seq)),
            Action::WakeAt(heartbeat.next),
        ]
    }

    /// The connection closed, with the WebSocket close code if one was given.
    pub fn on_closed(&mut self, code: Option<u16>) -> Vec<Action> {
        self.heartbeat = None;
        if let Some(reason) = code.and_then(FatalReason::from_close_code) {
            return vec![Action::Fatal(reason)];
        }
        // 4007: invalid sequence. 4009: session timed out. Neither can resume.
        if matches!(code, Some(4007 | 4009)) {
            self.forget_session();
        }
        vec![self.reconnect()]
    }

    fn on_hello(&mut self, now: Instant, frame: &Incoming) -> Vec<Action> {
        let Some(interval_ms) = frame.heartbeat_interval_ms().filter(|ms| *ms > 0) else {
            // Without an interval the connection cannot be kept alive.
            return vec![self.reconnect()];
        };
        let interval = Duration::from_millis(interval_ms);
        let next = now + interval.mul_f64(self.jitter);
        self.heartbeat = Some(Heartbeat {
            interval,
            next,
            awaiting_ack: false,
        });

        let handshake = match (&self.resumable, self.seq) {
            (Some(resumable), Some(seq)) => Outgoing::Resume {
                token: self.identify.token.clone(),
                session_id: resumable.session_id.clone(),
                seq,
            },
            _ => {
                self.forget_session();
                Outgoing::Identify(self.identify.clone())
            }
        };
        vec![Action::Send(handshake), Action::WakeAt(next)]
    }

    fn on_dispatch(&mut self, frame: Incoming) -> Vec<Action> {
        if let Some(seq) = frame.s {
            // A resume may replay events this client already processed.
            if self.seq.is_some_and(|last| seq <= last) {
                return Vec::new();
            }
            self.seq = Some(seq);
        }
        let Some(name) = frame.t else {
            return Vec::new();
        };
        let event = Event::from_dispatch(&name, frame.d);
        if let Event::Ready(ready) = &event {
            self.resumable = Some(Resumable {
                session_id: ready.session_id.clone(),
                resume_url: ready.resume_gateway_url.clone(),
            });
        }
        vec![Action::Emit(event)]
    }

    fn forget_session(&mut self) {
        self.resumable = None;
        self.seq = None;
    }

    /// Stops heartbeating on the current connection and asks for a new one.
    fn reconnect(&mut self) -> Action {
        self.heartbeat = None;
        match (&self.resumable, self.seq) {
            (Some(resumable), Some(_)) => Action::Reconnect {
                resume: true,
                url: resumable.resume_url.clone(),
            },
            _ => Action::Reconnect {
                resume: false,
                url: None,
            },
        }
    }
}
