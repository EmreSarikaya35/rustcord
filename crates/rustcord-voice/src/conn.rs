//! One voice connection: the signaling socket, the media socket and the
//! audio that flows between them and the sound card.
//!
//! [`connect`] starts a task that owns everything. It reports through
//! [`VoiceEvent`]s and is steered through the returned [`VoiceHandle`];
//! dropping the handle leaves the call.

use crate::secret::Secret;
use std::collections::HashMap;
use std::future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use rustcord_proto::Id;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::time::{MissedTickBehavior, interval, timeout};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::codec::{Decoder, Encoder, FRAME_LEN, SILENCE, level_db};
use crate::device::{AudioIo, AudioStatus, Side};
use crate::discovery;
use crate::e2ee::{self, Dave};
use crate::mixer::Mixer;
use crate::payload::{self, Command, Frame, MODES, Message, OPUS_PAYLOAD_TYPE, Received};
use crate::rtp::{self, FRAME_SAMPLES, Transport};

/// How loud the microphone must be to count as speech, by default.
pub const DEFAULT_THRESHOLD_DB: f32 = -45.0;

/// Frames sent after the microphone goes quiet, so word endings survive: 300 ms.
const HANG_FRAMES: u32 = 15;
/// Silence frames that tell the receivers a burst of speech has ended.
const TRAILING_SILENCE: u8 = 5;
/// How long after their last audio someone still counts as speaking.
const SPEAKING_LINGER: Duration = Duration::from_millis(300);
/// The most lost packets in a row that are concealed.
const MAX_CONCEALED: u16 = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(2);
const KEEPALIVE: Duration = Duration::from_secs(5);
/// Attempts to get the signaling socket back before the call is given up.
const MAX_ATTEMPTS: u32 = 5;

/// What is needed to join a call. `session_id` comes from the client's own
/// voice state, `endpoint` and `token` from the voice server update.
#[derive(Clone, Debug)]
pub struct VoiceParams {
    pub endpoint: String,
    /// The server the channel is in, or the channel itself for a private call.
    pub server_id: Id,
    pub channel_id: Id,
    pub user_id: Id,
    pub session_id: String,
    pub token: Secret<String>,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub muted: bool,
    pub deafened: bool,
    pub threshold_db: f32,
    pub output_volume: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndReason {
    /// The user left.
    Left,
    /// The server removed the client: kicked, moved or the channel is gone.
    Removed,
    /// The server no longer knows the session; joining again may work.
    SessionLost,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum VoiceEvent {
    Connecting,
    /// Media can flow.
    Connected,
    /// Whether the call is end-to-end encrypted, with its privacy code.
    Encryption {
        active: bool,
        code: Option<String>,
    },
    /// Which sound devices are in use, or why one is not.
    Audio(AudioStatus),
    /// Someone, possibly the user, started or stopped speaking.
    Speaking {
        user_id: Id,
        speaking: bool,
    },
    /// The round trip to the voice server.
    Latency(Duration),
    /// The signaling socket dropped and is being restored.
    Reconnecting,
    /// The call is over; nothing follows.
    Ended(EndReason),
}

enum Control {
    Mute(bool),
    Deafen(bool),
    Volume(f32),
    Threshold(f32),
    Devices {
        input: Option<String>,
        output: Option<String>,
    },
    Stop,
}

/// Steers a running call. Dropping it leaves the call.
pub struct VoiceHandle {
    control: UnboundedSender<Control>,
}

impl VoiceHandle {
    pub fn set_muted(&self, muted: bool) {
        let _ = self.control.send(Control::Mute(muted));
    }

    pub fn set_deafened(&self, deafened: bool) {
        let _ = self.control.send(Control::Deafen(deafened));
    }

    pub fn set_output_volume(&self, volume: f32) {
        let _ = self.control.send(Control::Volume(volume));
    }

    pub fn set_threshold_db(&self, threshold: f32) {
        let _ = self.control.send(Control::Threshold(threshold));
    }

    /// Switches to other sound devices; `None` is the system default.
    pub fn set_devices(&self, input: Option<String>, output: Option<String>) {
        let _ = self.control.send(Control::Devices { input, output });
    }

    pub fn disconnect(&self) {
        let _ = self.control.send(Control::Stop);
    }
}

impl Drop for VoiceHandle {
    fn drop(&mut self) {
        let _ = self.control.send(Control::Stop);
    }
}

/// Joins a call using the sound card. Must be called inside a Tokio runtime.
pub fn connect(params: VoiceParams, events: UnboundedSender<VoiceEvent>) -> VoiceHandle {
    start(params, events, None)
}

/// Joins a call with audio supplied by the caller instead of the sound
/// card: captured frames arrive on `frames`, received audio goes to `mixer`.
pub fn connect_with_audio(
    params: VoiceParams,
    events: UnboundedSender<VoiceEvent>,
    frames: UnboundedReceiver<Vec<i16>>,
    mixer: Arc<Mutex<Mixer>>,
) -> VoiceHandle {
    start(params, events, Some((frames, mixer)))
}

/// Audio supplied by the caller: captured frames and where to put received audio.
type ExternalAudio = (UnboundedReceiver<Vec<i16>>, Arc<Mutex<Mixer>>);

fn start(
    params: VoiceParams,
    events: UnboundedSender<VoiceEvent>,
    external: Option<ExternalAudio>,
) -> VoiceHandle {
    let (control, controls) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (frames_tx, own_frames) = mpsc::unbounded_channel();
        let (problems_tx, problems) = mpsc::unbounded_channel();
        let (frames, mixer, use_devices) = match external {
            Some((frames, mixer)) => (frames, mixer, false),
            None => (own_frames, Arc::new(Mutex::new(Mixer::default())), true),
        };
        if let Ok(mut mixer) = mixer.lock() {
            mixer.set_volume(params.output_volume);
        }
        let Ok(encoder) = Encoder::new() else {
            let _ = events.send(VoiceEvent::Ended(EndReason::Failed(
                "the audio codec did not start".to_owned(),
            )));
            return;
        };
        let mut call = Call {
            dave: Dave::new(params.user_id.0, params.channel_id.0),
            outbound: Outbound::new(encoder),
            muted: params.muted,
            deafened: params.deafened,
            threshold_db: params.threshold_db,
            params,
            events,
            mixer,
            media: None,
            pending_udp: None,
            users: HashMap::new(),
            inbound: HashMap::new(),
            seq_ack: None,
            sequence: 0,
            encryption: None,
            audio: None,
            frames_tx,
            problems_tx,
            use_devices,
            last_audio_restart: None,
            fallback: Fallback::default(),
        };
        let mut io = Io {
            frames,
            problems,
            controls,
        };
        call.run(&mut io).await;
    });
    VoiceHandle { control }
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The address of the signaling socket for an endpoint as the main gateway
/// hands it out. A full `ws://` address is kept, which the tests use.
fn socket_url(endpoint: &str) -> String {
    let endpoint = endpoint.trim_end_matches('/');
    if endpoint.starts_with("ws://") || endpoint.starts_with("wss://") {
        format!("{endpoint}/?v={}", payload::VERSION)
    } else {
        format!("wss://{endpoint}/?v={}", payload::VERSION)
    }
}

/// Why a signaling socket stopped being used.
enum End {
    Stop,
    Fatal(EndReason),
    /// The socket is gone but the session may live on.
    Dropped {
        established: bool,
    },
}

/// What the microphone side produced for one captured frame.
#[derive(Debug, PartialEq, Eq)]
enum Out {
    Speaking(bool),
    Packet { timestamp: u32, opus: Vec<u8> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Talk {
    Idle,
    Talking { hang: u32 },
    Trailing { left: u8 },
}

/// Decides, frame by frame, what of the microphone goes on the wire.
struct Outbound {
    encoder: Encoder,
    timestamp: u32,
    talk: Talk,
}

impl Outbound {
    fn new(encoder: Encoder) -> Self {
        Self {
            encoder,
            timestamp: 0,
            talk: Talk::Idle,
        }
    }

    fn on_frame(&mut self, pcm: &[i16; FRAME_LEN], muted: bool, threshold_db: f32) -> Vec<Out> {
        self.timestamp = self.timestamp.wrapping_add(FRAME_SAMPLES);
        let timestamp = self.timestamp;
        let loud = !muted && level_db(pcm) >= threshold_db;
        let mut out = Vec::new();
        let hang = match (self.talk, loud) {
            (_, true) => Some(HANG_FRAMES),
            (Talk::Talking { hang }, false) if hang > 0 && !muted => Some(hang - 1),
            _ => None,
        };
        match hang {
            Some(hang) => {
                if self.talk == Talk::Idle {
                    out.push(Out::Speaking(true));
                }
                self.talk = Talk::Talking { hang };
                if let Ok(opus) = self.encoder.encode(pcm) {
                    out.push(Out::Packet { timestamp, opus });
                }
            }
            None => {
                let left = match self.talk {
                    Talk::Idle => return out,
                    Talk::Talking { .. } => TRAILING_SILENCE,
                    Talk::Trailing { left } => left,
                };
                out.push(Out::Packet {
                    timestamp,
                    opus: SILENCE.to_vec(),
                });
                if left <= 1 {
                    self.talk = Talk::Idle;
                    out.push(Out::Speaking(false));
                } else {
                    self.talk = Talk::Trailing { left: left - 1 };
                }
            }
        }
        out
    }
}

/// The receiving side of one speaker.
struct Inbound {
    decoder: Decoder,
    last_sequence: Option<u16>,
    last_voice: Instant,
    speaking: bool,
}

struct Media {
    udp: UdpSocket,
    transport: Transport,
    ssrc: u32,
}

/// The channels the task listens on, apart from the sockets.
struct Io {
    frames: UnboundedReceiver<Vec<i16>>,
    problems: UnboundedReceiver<Side>,
    controls: UnboundedReceiver<Control>,
}

struct Call {
    params: VoiceParams,
    events: UnboundedSender<VoiceEvent>,
    mixer: Arc<Mutex<Mixer>>,
    dave: Dave,
    outbound: Outbound,
    muted: bool,
    deafened: bool,
    threshold_db: f32,
    media: Option<Media>,
    /// The media socket between address discovery and the session keys.
    pending_udp: Option<(UdpSocket, u32)>,
    /// Who sends under which stream id.
    users: HashMap<u32, Id>,
    inbound: HashMap<u32, Inbound>,
    /// The last numbered message seen, acknowledged in heartbeats.
    seq_ack: Option<u16>,
    sequence: u16,
    encryption: Option<(bool, Option<String>)>,
    audio: Option<AudioIo>,
    frames_tx: UnboundedSender<Vec<i16>>,
    problems_tx: UnboundedSender<Side>,
    use_devices: bool,
    last_audio_restart: Option<Instant>,
    fallback: Fallback,
}

/// Which chosen devices failed during this call and are replaced by the
/// system default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Fallback {
    input: bool,
    output: bool,
}

impl Fallback {
    fn failed(&mut self, side: Side) {
        match side {
            Side::Input => self.input = true,
            Side::Output => self.output = true,
        }
    }

    /// The input and output device to open.
    fn devices(self, params: &VoiceParams) -> (Option<String>, Option<String>) {
        (
            params.input_device.clone().filter(|_| !self.input),
            params.output_device.clone().filter(|_| !self.output),
        )
    }
}

async fn receive(media: Option<&Media>, buffer: &mut [u8]) -> std::io::Result<usize> {
    match media {
        Some(media) => media.udp.recv(buffer).await,
        None => future::pending().await,
    }
}

fn to_ws(frame: Frame) -> WsMessage {
    match frame {
        Frame::Text(text) => WsMessage::text(text),
        Frame::Binary(bytes) => WsMessage::binary(bytes),
    }
}

impl Call {
    fn emit(&self, event: VoiceEvent) {
        let _ = self.events.send(event);
    }

    async fn open_audio(&mut self) {
        if !self.use_devices {
            return;
        }
        // Close the old devices first: some systems refuse to open one twice.
        self.audio = None;
        let mixer = self.mixer.clone();
        let frames = self.frames_tx.clone();
        let problems = self.problems_tx.clone();
        let (input, output) = self.fallback.devices(&self.params);
        let opened = tokio::task::spawn_blocking(move || {
            AudioIo::start(mixer, frames, problems, input, output)
        })
        .await;
        if let Ok(audio) = opened {
            self.emit(VoiceEvent::Audio(audio.status.clone()));
            self.audio = Some(audio);
        }
    }

    async fn run(&mut self, io: &mut Io) {
        self.emit(VoiceEvent::Connecting);
        self.open_audio().await;
        let url = socket_url(&self.params.endpoint);
        let mut attempt = 0u32;
        let reason = loop {
            let resume = self.media.is_some();
            let connecting = timeout(CONNECT_TIMEOUT, connect_async(url.as_str()));
            let connected = tokio::select! {
                connected = connecting => connected,
                stop = wait_for_stop(&mut io.controls) => {
                    let () = stop;
                    break EndReason::Left;
                }
            };
            if let Ok(Ok((socket, _))) = connected {
                match self.run_socket(socket, resume, io).await {
                    End::Stop => break EndReason::Left,
                    End::Fatal(reason) => break reason,
                    End::Dropped { established } => {
                        if established {
                            attempt = 0;
                        }
                    }
                }
            }
            attempt += 1;
            if attempt > MAX_ATTEMPTS {
                break EndReason::Failed("the voice server cannot be reached".to_owned());
            }
            self.emit(VoiceEvent::Reconnecting);
            let pause = Duration::from_millis(500 * 2u64.pow(attempt.min(4)));
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                () = wait_for_stop(&mut io.controls) => break EndReason::Left,
            }
        };
        self.audio = None;
        if let Ok(mut mixer) = self.mixer.lock() {
            mixer.clear();
        }
        self.emit(VoiceEvent::Ended(reason));
    }

    async fn send(&self, socket: &mut Socket, command: Command) -> Result<(), End> {
        socket
            .send(to_ws(command.encode()))
            .await
            .map_err(|_| End::Dropped {
                established: self.media.is_some(),
            })
    }

    async fn send_all(&self, socket: &mut Socket, commands: Vec<Command>) -> Result<(), End> {
        for command in commands {
            self.send(socket, command).await?;
        }
        Ok(())
    }

    async fn run_socket(&mut self, mut socket: Socket, resume: bool, io: &mut Io) -> End {
        let hello = if resume {
            Command::Resume {
                server_id: self.params.server_id,
                session_id: self.params.session_id.clone(),
                token: self.params.token.clone(),
                seq_ack: self.seq_ack,
            }
        } else {
            Command::Identify {
                server_id: self.params.server_id,
                user_id: self.params.user_id,
                session_id: self.params.session_id.clone(),
                token: self.params.token.clone(),
                max_dave_version: e2ee::MAX_VERSION,
            }
        };
        if let Err(end) = self.send(&mut socket, hello).await {
            return end;
        }
        // Audio captured while there was no connection is stale.
        while io.frames.try_recv().is_ok() {}

        let mut heartbeat: Option<tokio::time::Interval> = None;
        let mut heartbeat_sent: Option<Instant> = None;
        let mut unanswered = 0u32;
        let mut linger = interval(Duration::from_millis(100));
        linger.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut keepalive = interval(KEEPALIVE);
        let mut keepalive_count = 0u32;
        let mut buffer = [0u8; 2048];

        loop {
            let beat = async {
                match heartbeat.as_mut() {
                    Some(heartbeat) => heartbeat.tick().await,
                    None => future::pending().await,
                }
            };
            let step: Result<(), End> = tokio::select! {
                message = socket.next() => match message {
                    Some(Ok(WsMessage::Text(text))) => match payload::decode_text(&text) {
                        Ok(received) => {
                            self.on_message(&mut socket, received, &mut heartbeat, &mut heartbeat_sent, &mut unanswered).await
                        }
                        // One unreadable message is not worth dropping the call.
                        Err(_) => Ok(()),
                    },
                    Some(Ok(WsMessage::Binary(bytes))) => match payload::decode_binary(&bytes) {
                        Ok(received) => {
                            self.on_message(&mut socket, received, &mut heartbeat, &mut heartbeat_sent, &mut unanswered).await
                        }
                        Err(_) => Ok(()),
                    },
                    Some(Ok(WsMessage::Close(frame))) => Err(self.on_close(frame.map(|frame| u16::from(frame.code)))),
                    Some(Ok(_)) => Ok(()),
                    Some(Err(_)) | None => Err(End::Dropped { established: self.media.is_some() }),
                },
                _ = beat => {
                    if unanswered >= 2 {
                        Err(End::Dropped { established: self.media.is_some() })
                    } else {
                        unanswered += 1;
                        heartbeat_sent = Some(Instant::now());
                        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
                        self.send(&mut socket, Command::Heartbeat { nonce, seq_ack: self.seq_ack }).await
                    }
                }
                Some(frame) = io.frames.recv() => self.on_captured(&mut socket, &frame).await,
                received = receive(self.media.as_ref(), &mut buffer) => match received {
                    Ok(len) => {
                        let commands = self.on_packet(&buffer[..len]);
                        self.send_all(&mut socket, commands).await
                    }
                    // A media socket error is usually one refused datagram.
                    Err(_) => Ok(()),
                },
                _ = linger.tick() => {
                    self.expire_speaking();
                    Ok(())
                }
                _ = keepalive.tick() => {
                    if let Some(media) = &self.media {
                        keepalive_count = keepalive_count.wrapping_add(1);
                        let mut packet = [0u8; 8];
                        packet[..4].copy_from_slice(&keepalive_count.to_le_bytes());
                        let _ = media.udp.send(&packet).await;
                    }
                    Ok(())
                }
                Some(problem) = io.problems.recv() => {
                    self.on_audio_problem(problem).await;
                    Ok(())
                }
                control = io.controls.recv() => match control {
                    Some(Control::Stop) | None => {
                        let _ = socket.close(None).await;
                        Err(End::Stop)
                    }
                    Some(control) => {
                        self.on_control(control).await;
                        Ok(())
                    }
                },
            };
            if let Err(end) = step {
                return end;
            }
        }
    }

    fn on_close(&mut self, code: Option<u16>) -> End {
        match code {
            Some(4014 | 4021 | 4022) => End::Fatal(EndReason::Removed),
            Some(4006 | 4009) => End::Fatal(EndReason::SessionLost),
            Some(4004) => End::Fatal(EndReason::Failed(
                "the voice server refused the login".to_owned(),
            )),
            Some(4011) => End::Fatal(EndReason::Failed(
                "the voice server was not found".to_owned(),
            )),
            Some(4016) => End::Fatal(EndReason::Failed("no shared encryption mode".to_owned())),
            Some(4017) => End::Fatal(EndReason::Failed(
                "the call requires end-to-end encryption".to_owned(),
            )),
            _ => End::Dropped {
                established: self.media.is_some(),
            },
        }
    }

    async fn on_control(&mut self, control: Control) {
        match control {
            Control::Mute(muted) => self.muted = muted,
            Control::Deafen(deafened) => {
                self.deafened = deafened;
                if deafened && let Ok(mut mixer) = self.mixer.lock() {
                    mixer.clear();
                }
            }
            Control::Volume(volume) => {
                if let Ok(mut mixer) = self.mixer.lock() {
                    mixer.set_volume(volume);
                }
            }
            Control::Threshold(threshold) => self.threshold_db = threshold,
            Control::Devices { input, output } => {
                self.params.input_device = input;
                self.params.output_device = output;
                self.fallback = Fallback::default();
                self.open_audio().await;
            }
            Control::Stop => {}
        }
    }

    /// A sound device went away, often because it was unplugged: use the
    /// system default for that side for the rest of the call. The user's
    /// choice itself is kept for the next call.
    async fn on_audio_problem(&mut self, side: Side) {
        let recently = self
            .last_audio_restart
            .is_some_and(|at| at.elapsed() < Duration::from_secs(3));
        if recently {
            return;
        }
        self.last_audio_restart = Some(Instant::now());
        self.fallback.failed(side);
        self.open_audio().await;
    }

    async fn on_message(
        &mut self,
        socket: &mut Socket,
        received: Received,
        heartbeat: &mut Option<tokio::time::Interval>,
        heartbeat_sent: &mut Option<Instant>,
        unanswered: &mut u32,
    ) -> Result<(), End> {
        if let Some(seq) = received.seq {
            self.seq_ack = Some(seq);
        }
        let commands = match received.message {
            Message::Hello {
                heartbeat_interval_ms,
            } => {
                let mut timer = interval(Duration::from_millis(heartbeat_interval_ms.max(100)));
                timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
                *heartbeat = Some(timer);
                Vec::new()
            }
            Message::HeartbeatAck => {
                *unanswered = 0;
                if let Some(sent) = heartbeat_sent.take() {
                    self.emit(VoiceEvent::Latency(sent.elapsed()));
                }
                Vec::new()
            }
            Message::Ready {
                ssrc,
                ip,
                port,
                modes,
            } => {
                let Some(mode) = MODES
                    .iter()
                    .find(|mode| modes.iter().any(|offered| offered == *mode))
                else {
                    return Err(End::Fatal(EndReason::Failed(
                        "no shared encryption mode".to_owned(),
                    )));
                };
                let (udp, address, own_port) = discover(&ip, port, ssrc)
                    .await
                    .map_err(|reason| End::Fatal(EndReason::Failed(reason)))?;
                self.pending_udp = Some((udp, ssrc));
                vec![Command::SelectProtocol {
                    address,
                    port: own_port,
                    mode: (*mode).to_owned(),
                }]
            }
            Message::SessionDescription {
                mode,
                secret_key,
                dave_version,
            } => {
                let Some((udp, ssrc)) = self.pending_udp.take() else {
                    return Ok(());
                };
                let transport = Transport::new(&mode, &secret_key)
                    .map_err(|error| End::Fatal(EndReason::Failed(error.to_string())))?;
                self.media = Some(Media {
                    udp,
                    transport,
                    ssrc,
                });
                self.emit(VoiceEvent::Connected);
                self.dave.on_session_description(dave_version)
            }
            Message::Resumed => {
                self.emit(VoiceEvent::Connected);
                Vec::new()
            }
            Message::Speaking { user_id, ssrc, .. } => {
                self.users.insert(ssrc, user_id);
                Vec::new()
            }
            Message::ClientsConnect(users) => {
                for user in users {
                    self.dave.member_joined(user.0);
                }
                Vec::new()
            }
            Message::ClientDisconnect(user) => {
                self.dave.member_left(user.0);
                self.forget(user);
                Vec::new()
            }
            Message::PrepareTransition {
                transition_id,
                protocol_version,
            } => self
                .dave
                .on_prepare_transition(transition_id, protocol_version),
            Message::ExecuteTransition { transition_id } => {
                self.dave.on_execute_transition(transition_id);
                Vec::new()
            }
            Message::PrepareEpoch {
                epoch,
                protocol_version,
            } => self.dave.on_prepare_epoch(epoch, protocol_version),
            Message::ExternalSender(data) => {
                self.dave.on_external_sender(&data);
                Vec::new()
            }
            Message::Proposals { revoke, data } => self.dave.on_proposals(revoke, &data),
            Message::AnnounceCommit {
                transition_id,
                commit,
            } => self.dave.on_commit(transition_id, &commit),
            Message::Welcome {
                transition_id,
                welcome,
            } => self.dave.on_welcome(transition_id, &welcome),
            Message::Other(_) => Vec::new(),
        };
        self.send_all(socket, commands).await?;
        self.report_encryption();
        Ok(())
    }

    fn report_encryption(&mut self) {
        if self.media.is_none() {
            return;
        }
        let now = (self.dave.is_active(), self.dave.privacy_code());
        if self.encryption.as_ref() != Some(&now) {
            self.encryption = Some(now.clone());
            self.emit(VoiceEvent::Encryption {
                active: now.0,
                code: now.1,
            });
        }
    }

    /// Drops everything known about someone who left the call.
    fn forget(&mut self, user: Id) {
        let streams: Vec<u32> = self
            .users
            .iter()
            .filter(|(_, owner)| **owner == user)
            .map(|(ssrc, _)| *ssrc)
            .collect();
        for ssrc in streams {
            self.users.remove(&ssrc);
            if let Some(inbound) = self.inbound.remove(&ssrc)
                && inbound.speaking
            {
                self.emit(VoiceEvent::Speaking {
                    user_id: user,
                    speaking: false,
                });
            }
            if let Ok(mut mixer) = self.mixer.lock() {
                mixer.remove(ssrc);
            }
        }
    }

    fn expire_speaking(&mut self) {
        for (ssrc, inbound) in &mut self.inbound {
            if inbound.speaking && inbound.last_voice.elapsed() > SPEAKING_LINGER {
                inbound.speaking = false;
                if let Some(user) = self.users.get(ssrc) {
                    let _ = self.events.send(VoiceEvent::Speaking {
                        user_id: *user,
                        speaking: false,
                    });
                }
            }
        }
    }

    /// One frame from the microphone.
    async fn on_captured(&mut self, socket: &mut Socket, frame: &[i16]) -> Result<(), End> {
        let Ok(frame) = <&[i16; FRAME_LEN]>::try_from(frame) else {
            return Ok(());
        };
        if self.media.is_none() {
            return Ok(());
        }
        for out in self.outbound.on_frame(frame, self.muted, self.threshold_db) {
            match out {
                Out::Speaking(speaking) => {
                    let Some(ssrc) = self.media.as_ref().map(|media| media.ssrc) else {
                        continue;
                    };
                    self.send(socket, Command::Speaking { speaking, ssrc })
                        .await?;
                    self.emit(VoiceEvent::Speaking {
                        user_id: self.params.user_id,
                        speaking,
                    });
                }
                Out::Packet { timestamp, opus } => {
                    // A frame that cannot be encrypted yet is dropped, never sent in the clear.
                    let Some(frame) = self.dave.encrypt(&opus) else {
                        continue;
                    };
                    let Some(media) = &mut self.media else {
                        continue;
                    };
                    self.sequence = self.sequence.wrapping_add(1);
                    let packet = media.transport.seal(
                        OPUS_PAYLOAD_TYPE,
                        self.sequence,
                        timestamp,
                        media.ssrc,
                        &frame,
                    );
                    let _ = media.udp.send(&packet).await;
                }
            }
        }
        Ok(())
    }

    /// One datagram from the media socket. Returns what to tell the server,
    /// which is only ever a request to renegotiate the encryption.
    fn on_packet(&mut self, packet: &[u8]) -> Vec<Command> {
        let Some(media) = &self.media else {
            return Vec::new();
        };
        if packet.len() < rtp::HEADER_LEN || rtp::is_rtcp(packet) {
            return Vec::new();
        }
        let Ok((header, body)) = media.transport.open(packet) else {
            return Vec::new();
        };
        if header.payload_type != OPUS_PAYLOAD_TYPE {
            return Vec::new();
        }
        // Without knowing the sender the frame cannot be decrypted or shown.
        let Some(user) = self.users.get(&header.ssrc).copied() else {
            return Vec::new();
        };
        let (frame, commands) = self.dave.decrypt(user.0, &body);
        let Some(frame) = frame else {
            return commands;
        };
        let inbound = match self.inbound.entry(header.ssrc) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let Ok(decoder) = Decoder::new() else {
                    return commands;
                };
                entry.insert(Inbound {
                    decoder,
                    last_sequence: None,
                    last_voice: Instant::now(),
                    speaking: false,
                })
            }
        };
        let mut pcm = Vec::new();
        if let Some(last) = inbound.last_sequence {
            let gap = header.sequence.wrapping_sub(last);
            if gap == 0 || gap > u16::MAX / 2 {
                // A duplicate or a packet that arrived too late.
                return commands;
            }
            if gap <= MAX_CONCEALED {
                for _ in 1..gap {
                    if let Ok(concealed) = inbound.decoder.decode(None) {
                        pcm.extend(concealed);
                    }
                }
            }
        }
        inbound.last_sequence = Some(header.sequence);
        let Ok(decoded) = inbound.decoder.decode(Some(&frame)) else {
            return commands;
        };
        pcm.extend(decoded);
        if !self.deafened
            && let Ok(mut mixer) = self.mixer.lock()
        {
            mixer.push(header.ssrc, &pcm);
        }
        if frame != SILENCE {
            inbound.last_voice = Instant::now();
            if !inbound.speaking {
                inbound.speaking = true;
                let _ = self.events.send(VoiceEvent::Speaking {
                    user_id: user,
                    speaking: true,
                });
            }
        }
        commands
    }
}

async fn wait_for_stop(controls: &mut UnboundedReceiver<Control>) {
    loop {
        match controls.recv().await {
            Some(Control::Stop) | None => return,
            Some(_) => {}
        }
    }
}

/// Opens the media socket and asks the server which address it sees.
async fn discover(ip: &str, port: u16, ssrc: u32) -> Result<(UdpSocket, String, u16), String> {
    let failed = |_| "the media connection could not be opened".to_owned();
    let udp = UdpSocket::bind("0.0.0.0:0").await.map_err(failed)?;
    udp.connect((ip, port)).await.map_err(failed)?;
    let request = discovery::request(ssrc);
    let mut buffer = [0u8; 128];
    for _ in 0..3 {
        udp.send(&request).await.map_err(failed)?;
        if let Ok(Ok(len)) = timeout(DISCOVERY_TIMEOUT, udp.recv(&mut buffer)).await
            && let Some((address, own_port)) = discovery::parse_response(&buffer[..len])
        {
            return Ok((udp, address, own_port));
        }
    }
    Err("the voice server did not answer on the media connection".to_owned())
}

#[cfg(test)]
mod tests;
