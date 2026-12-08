//! WebSocket driver for the gateway.
//!
//! All protocol decisions live in [`Session`]; this module only moves bytes,
//! keeps time and reconnects with backoff.

use std::future;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::gateway::{Action, Event, FatalReason, Identify, Incoming, Outgoing, Session};

/// Default gateway address.
pub const DEFAULT_GATEWAY_URL: &str = "wss://gateway.discord.gg";

const API_VERSION: u8 = 9;

/// How long to wait for the TCP, TLS and WebSocket handshakes together.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Updates buffered for the consumer before the driver waits for it.
const UPDATE_BUFFER: usize = 256;

#[derive(Clone, Debug)]
pub struct GatewayConfig {
    /// Gateway address without query string, e.g. [`DEFAULT_GATEWAY_URL`].
    pub url: String,
    pub identify: Identify,
    pub backoff: Backoff,
    /// How long a new connection may take to produce a session before it
    /// is dropped and tried again.
    pub handshake_timeout: Duration,
}

/// The handshake timeout for normal use.
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Delay between reconnection attempts: `initial`, doubling up to `max`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    pub initial: Duration,
    pub max: Duration,
    /// How long a session has to hold before the delays start over. A
    /// connection that is accepted and dropped again right away would
    /// otherwise be retried every second without end.
    pub stable_after: Duration,
    /// The least time between two fresh logins (as opposed to resumed
    /// sessions). Discord accepts one every five seconds and only a
    /// limited number a day.
    pub fresh_spacing: Duration,
    /// The longest extra wait before a fresh login that follows a session
    /// Discord declared invalid; the wait is picked at random up to this.
    pub invalid_wait: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            initial: Duration::from_secs(1),
            max: Duration::from_secs(120),
            stable_after: Duration::from_secs(30),
            fresh_spacing: Duration::from_secs(6),
            invalid_wait: Duration::from_secs(4),
        }
    }
}

/// Frames the client may send on its own account within [`COMMAND_WINDOW`].
/// Discord closes a connection that sends more than 120 a minute; the rest
/// is left for heartbeats.
const COMMAND_LIMIT: usize = 100;
const COMMAND_WINDOW: Duration = Duration::from_secs(60);

/// The delay before reconnection attempt number `attempt`, counted from 1.
pub fn backoff_delay(backoff: &Backoff, attempt: u32) -> Duration {
    if attempt == 0 {
        return Duration::ZERO;
    }
    let factor = 1u32.checked_shl(attempt - 1).unwrap_or(u32::MAX);
    backoff
        .initial
        .checked_mul(factor)
        .map_or(backoff.max, |delay| delay.min(backoff.max))
}

// Events vastly outnumber status changes, so boxing them would only add an
// allocation per event.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum GatewayUpdate {
    Event(Event),
    Status(ConnStatus),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnStatus {
    /// The first connection attempt is under way.
    Connecting,
    /// The session is established or resumed.
    Connected,
    /// The connection was lost; this is reconnection attempt `attempt`.
    Reconnecting { attempt: u32 },
    /// The gateway refused the session for good. The driver has stopped.
    Failed(FatalReason),
}

/// Keeps the gateway connection alive. Dropping it closes the connection.
#[derive(Debug)]
pub struct GatewayHandle {
    commands: mpsc::UnboundedSender<Outgoing>,
    shutdown: Arc<Notify>,
    task: Option<JoinHandle<()>>,
}

impl GatewayHandle {
    /// Queues a frame. It is sent once the session is established; frames
    /// queued while disconnected go out after the next READY or RESUMED.
    pub fn send(&self, frame: Outgoing) {
        let _ = self.commands.send(frame);
    }

    /// Asks the driver to close the connection and stop.
    pub fn shutdown(&self) {
        self.shutdown.notify_one();
    }

    /// Completes when the driver has stopped.
    pub async fn finished(mut self) {
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for GatewayHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Starts the gateway driver on the current tokio runtime.
///
/// The receiver yields connection status changes and events. It ends when the
/// driver stops: after [`ConnStatus::Failed`], a shutdown, or when the
/// receiver itself is dropped.
pub fn connect(config: GatewayConfig) -> (mpsc::Receiver<GatewayUpdate>, GatewayHandle) {
    let (updates, receiver) = mpsc::channel(UPDATE_BUFFER);
    let shutdown = Arc::new(Notify::new());
    let (commands, command_receiver) = mpsc::unbounded_channel();
    let driver = Driver {
        commands: command_receiver,
        established: false,
        established_at: None,
        last_fresh: None,
        sent: std::collections::VecDeque::new(),
        session: Session::new(config.identify.clone()).with_jitter(random_fraction()),
        config,
        updates,
        attempt: 0,
    };
    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move {
            tokio::select! {
                () = driver.run() => {}
                () = shutdown.notified() => {}
            }
        }
    });
    (
        receiver,
        GatewayHandle {
            commands,
            shutdown,
            task: Some(task),
        },
    )
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Why a connection ended.
enum Outcome {
    /// `resume` says whether the session can be picked up again; `None`
    /// when nothing about it changed.
    Reconnect {
        url: Option<String>,
        resume: Option<bool>,
    },
    Stop,
}

struct Driver {
    config: GatewayConfig,
    session: Session,
    updates: mpsc::Sender<GatewayUpdate>,
    commands: mpsc::UnboundedReceiver<Outgoing>,
    /// Whether the current connection has an identified or resumed session.
    established: bool,
    /// Consecutive failed attempts since a session last held.
    attempt: u32,
    /// When the current or latest connection got its session.
    established_at: Option<Instant>,
    /// When the latest connection that had to log in afresh was started.
    last_fresh: Option<Instant>,
    /// When the latest frames asked for by the client were sent.
    sent: std::collections::VecDeque<Instant>,
}

impl Driver {
    async fn run(mut self) {
        let mut url = self.config.url.clone();
        // Whether the next connection picks an old session up again.
        let mut resume = false;
        loop {
            let status = match self.attempt {
                0 => ConnStatus::Connecting,
                attempt => ConnStatus::Reconnecting { attempt },
            };
            if !self.send(GatewayUpdate::Status(status)).await {
                return;
            }
            let backoff = self.config.backoff;
            let delay = backoff_delay(&backoff, self.attempt);
            let mut delay = delay + delay.mul_f64(0.25 * random_fraction());
            if !resume {
                if self.attempt > 0 {
                    // Discord asks for a short random wait before logging
                    // in again after it gave a session up.
                    delay += backoff.invalid_wait.mul_f64(random_fraction());
                }
                if let Some(last) = self.last_fresh {
                    let spaced =
                        (last + backoff.fresh_spacing).saturating_duration_since(Instant::now());
                    delay = delay.max(spaced);
                }
            }
            tokio::time::sleep(delay).await;

            let connecting = connect_async(gateway_url(&url));
            let outcome = match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
                Ok(Ok((socket, _response))) => {
                    if !resume {
                        self.last_fresh = Some(Instant::now());
                    }
                    self.run_connection(socket).await
                }
                // Could not connect at all; the session itself is untouched.
                _ => Outcome::Reconnect {
                    url: None,
                    resume: None,
                },
            };
            match outcome {
                Outcome::Stop => return,
                Outcome::Reconnect {
                    url: next,
                    resume: next_resume,
                } => {
                    url = next.unwrap_or_else(|| self.config.url.clone());
                    resume = next_resume.unwrap_or(resume);
                    // Only a session that held for a while counts as a
                    // recovery; one that was dropped again at once keeps
                    // the waits growing.
                    let held = self
                        .established_at
                        .take()
                        .is_some_and(|at| at.elapsed() >= backoff.stable_after);
                    self.attempt = if held {
                        1
                    } else {
                        self.attempt.saturating_add(1)
                    };
                }
            }
        }
    }

    async fn run_connection(&mut self, mut socket: Socket) -> Outcome {
        let mut wake: Option<Instant> = None;
        self.established = false;
        // A socket that connects but never produces a session would
        // otherwise be waited on forever.
        let handshake = tokio::time::sleep(self.config.handshake_timeout);
        tokio::pin!(handshake);
        loop {
            let tick = async {
                match wake {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => future::pending().await,
                }
            };
            let now = Instant::now();
            while self
                .sent
                .front()
                .is_some_and(|at| now.duration_since(*at) >= COMMAND_WINDOW)
            {
                self.sent.pop_front();
            }
            // When the next frame of the client's own may go out, if not now.
            let held_until = (self.sent.len() >= COMMAND_LIMIT)
                .then(|| self.sent.front().map(|at| *at + COMMAND_WINDOW))
                .flatten();
            let actions = tokio::select! {
                message = socket.next() => match message {
                    Some(Ok(Message::Text(text))) => match Incoming::parse(&text) {
                        Ok(frame) => self.session.on_frame(Instant::now(), frame),
                        // One unreadable frame is not worth dropping the session.
                        Err(_) => Vec::new(),
                    },
                    Some(Ok(Message::Close(frame))) => {
                        self.session.on_closed(frame.map(|f| u16::from(f.code)))
                    }
                    Some(Ok(_)) => Vec::new(),
                    Some(Err(_)) | None => self.session.on_closed(None),
                },
                () = tick => {
                    wake = None;
                    self.session.on_tick(Instant::now())
                }
                () = &mut handshake, if !self.established => self.session.on_closed(None),
                Some(frame) = self.commands.recv(), if self.established && held_until.is_none() => {
                    self.sent.push_back(Instant::now());
                    vec![Action::Send(frame)]
                }
                () = async {
                    match held_until {
                        Some(at) => tokio::time::sleep_until(at.into()).await,
                        None => future::pending().await,
                    }
                } => Vec::new(),
            };

            for action in actions {
                match action {
                    Action::Send(frame) => {
                        if socket.send(Message::text(frame.to_json())).await.is_err() {
                            let resume =
                                self.session.on_closed(None).iter().find_map(
                                    |action| match action {
                                        Action::Reconnect { resume, .. } => Some(*resume),
                                        _ => None,
                                    },
                                );
                            return Outcome::Reconnect { url: None, resume };
                        }
                    }
                    Action::Emit(event) => {
                        if matches!(event, Event::Ready(_) | Event::Resumed) {
                            self.established = true;
                            self.established_at = Some(Instant::now());
                            if !self
                                .send(GatewayUpdate::Status(ConnStatus::Connected))
                                .await
                            {
                                return Outcome::Stop;
                            }
                        }
                        if !self.send(GatewayUpdate::Event(event)).await {
                            return Outcome::Stop;
                        }
                    }
                    Action::WakeAt(at) => wake = Some(at),
                    Action::Reconnect { url, resume } => {
                        let _ = socket.close(None).await;
                        return Outcome::Reconnect {
                            url,
                            resume: Some(resume),
                        };
                    }
                    Action::Fatal(reason) => {
                        self.send(GatewayUpdate::Status(ConnStatus::Failed(reason)))
                            .await;
                        return Outcome::Stop;
                    }
                }
            }
        }
    }

    /// Delivers an update. Returns false when nobody is listening any more.
    async fn send(&self, update: GatewayUpdate) -> bool {
        self.updates.send(update).await.is_ok()
    }
}

fn gateway_url(base: &str) -> String {
    format!(
        "{}/?v={API_VERSION}&encoding=json",
        base.trim_end_matches('/')
    )
}

/// A value in `0.0..1.0` that differs between calls. Used only to spread out
/// heartbeats and reconnections, so clock noise is random enough.
fn random_fraction() -> f64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    f64::from(nanos % 1_000_000) / 1_000_000.0
}
