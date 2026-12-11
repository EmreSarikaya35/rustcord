//! One voice connection: the signaling socket, the media socket and the
//! audio that flows between them and the sound card.
//!
//! [`connect`] starts a task that owns everything. It reports through
//! [`VoiceEvent`]s and is steered through the returned [`VoiceHandle`];
//! dropping the handle leaves the call.

use crate::secret::Secret;
use std::collections::HashMap;
use std::future;
use std::sync::atomic::{AtomicBool, Ordering};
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
use crate::payload::{
    self, Command, Frame, H264_PAYLOAD_TYPE, MODES, Message, OPUS_PAYLOAD_TYPE, Received,
    VideoShape,
};
use crate::rtp::{self, FRAME_SAMPLES, Transport};
use crate::video::codec::{VideoDecoder, VideoEncoder};
use crate::video::h264::{self, Depacketizer};
use crate::video::{Content, Pictures, VideoError};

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
/// Decoded-frame backlog per video stream before frames are dropped.
const VIDEO_QUEUE: usize = 30;
/// The client's own video offers a fresh start this often.
const KEYFRAME_EVERY: Duration = Duration::from_secs(3);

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
    /// How much the microphone is amplified; 1.0 leaves it as it is.
    pub input_volume: f32,
    /// Nothing is captured or sent: the connection only watches, as with
    /// someone else's screen share.
    pub listen_only: bool,
    /// Whether the others' video is wanted from the start.
    pub want_video: bool,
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
    /// Someone's video started or stopped. In a call it is their camera, on
    /// a stream connection the shared screen.
    Video {
        user_id: Id,
        on: bool,
    },
    /// A new picture of `user_id` waits in [`VoiceHandle::pictures`].
    PictureReady {
        user_id: Id,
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
    /// How loud each of the others is played, by user id; 1.0 when not named.
    UserGains(HashMap<u64, f32>),
    /// Whether background noise is taken out of the microphone.
    NoiseSuppression(bool),
    Threshold(f32),
    InputVolume(f32),
    Devices {
        input: Option<String>,
        output: Option<String>,
    },
    WantVideo(bool),
    /// The client's own video starts with this shape, or stops.
    Video(Option<VideoShape>),
    /// One encoded frame of the client's own video.
    VideoFrame(Vec<u8>),
    Stop,
}

/// Steers a running call. Dropping it leaves the call.
pub struct VoiceHandle {
    control: UnboundedSender<Control>,
    pictures: Pictures,
    /// Set when a viewer needs a frame that stands on its own.
    keyframe_wanted: Arc<AtomicBool>,
}

/// Where the pictures of the client's own camera or screen go. Dropping it
/// ends the video.
pub struct VideoInput {
    frames: std::sync::mpsc::SyncSender<Vec<u8>>,
    width: usize,
    height: usize,
}

impl VideoInput {
    /// The size every picture must have.
    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Hands over one picture, four bytes per pixel in blue, green, red,
    /// alpha order. A picture that comes while the last one is still being
    /// encoded is dropped; `false` means the video has ended.
    pub fn push(&self, bgra: Vec<u8>) -> bool {
        !matches!(
            self.frames.try_send(bgra),
            Err(std::sync::mpsc::TrySendError::Disconnected(_))
        )
    }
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

    /// Sets how loud single people are played: 0.0 silences someone, 1.0
    /// (or leaving them out) plays them as received, up to 2.0.
    pub fn set_user_gains(&self, gains: HashMap<u64, f32>) {
        let _ = self.control.send(Control::UserGains(gains));
    }

    /// Turns the removal of background noise from the microphone on or off.
    pub fn set_noise_suppression(&self, on: bool) {
        let _ = self.control.send(Control::NoiseSuppression(on));
    }

    pub fn set_input_volume(&self, volume: f32) {
        let _ = self.control.send(Control::InputVolume(volume));
    }

    pub fn set_threshold_db(&self, threshold: f32) {
        let _ = self.control.send(Control::Threshold(threshold));
    }

    /// Switches to other sound devices; `None` is the system default.
    pub fn set_devices(&self, input: Option<String>, output: Option<String>) {
        let _ = self.control.send(Control::Devices { input, output });
    }

    /// Where received pictures wait, see [`VoiceEvent::PictureReady`].
    pub fn pictures(&self) -> Pictures {
        self.pictures.clone()
    }

    /// Asks the server to send, or to stop sending, the others' video.
    pub fn set_video_wanted(&self, wanted: bool) {
        let _ = self.control.send(Control::WantVideo(wanted));
    }

    /// Starts sending video of the given shape. Pictures pushed into the
    /// result are encoded on a thread of their own.
    pub fn start_video(
        &self,
        shape: VideoShape,
        content: Content,
    ) -> Result<VideoInput, VideoError> {
        let (width, height) = (shape.width as usize, shape.height as usize);
        let mut encoder = VideoEncoder::new(
            width,
            height,
            shape.frames_per_second as f32,
            shape.bits_per_second,
            content,
        )?;
        let (frames, incoming) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
        let control = self.control.clone();
        let keyframe_wanted = self.keyframe_wanted.clone();
        keyframe_wanted.store(false, Ordering::Relaxed);
        let _ = control.send(Control::Video(Some(shape)));
        let spawned = std::thread::Builder::new()
            .name("rustcord-video-out".to_owned())
            .spawn(move || {
                let mut last_keyframe = Instant::now();
                while let Ok(picture) = incoming.recv() {
                    // Viewers who lost a packet cannot ask again reliably,
                    // so a fresh start is offered at a steady pace too.
                    if keyframe_wanted.swap(false, Ordering::Relaxed)
                        || last_keyframe.elapsed() >= KEYFRAME_EVERY
                    {
                        encoder.request_keyframe();
                        last_keyframe = Instant::now();
                    }
                    match encoder.encode(&picture) {
                        Ok(frame) if frame.is_empty() => {}
                        Ok(frame) => {
                            if control.send(Control::VideoFrame(frame)).is_err() {
                                return;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let _ = control.send(Control::Video(None));
            });
        if spawned.is_err() {
            let _ = self.control.send(Control::Video(None));
            return Err(VideoError::Codec(
                "could not start the video thread".to_owned(),
            ));
        }
        Ok(VideoInput {
            frames,
            width,
            height,
        })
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
/// The frame made louder or quieter, without wrapping around at the limits.
fn amplify(frame: &[i16; FRAME_LEN], volume: f32) -> [i16; FRAME_LEN] {
    let mut out = [0; FRAME_LEN];
    for (to, from) in out.iter_mut().zip(frame) {
        *to = (f32::from(*from) * volume).clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
    }
    out
}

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
    let pictures = Pictures::default();
    let keyframe_wanted = Arc::new(AtomicBool::new(false));
    let handle = VoiceHandle {
        control,
        pictures: pictures.clone(),
        keyframe_wanted: keyframe_wanted.clone(),
    };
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
        let want_video = params.want_video;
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
            user_gains: HashMap::new(),
            denoiser: None,
            threshold_db: params.threshold_db,
            input_volume: params.input_volume,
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
            pictures,
            keyframe_wanted,
            video_users: HashMap::new(),
            video_in: HashMap::new(),
            own_video: None,
            want_video,
            sending: None,
        };
        let mut io = Io {
            frames,
            problems,
            controls,
        };
        call.run(&mut io).await;
    });
    handle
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
    user_gains: HashMap<u64, f32>,
    /// Cleans the microphone of background noise while it is there.
    denoiser: Option<crate::denoise::Denoiser>,
    threshold_db: f32,
    input_volume: f32,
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
    pictures: Pictures,
    keyframe_wanted: Arc<AtomicBool>,
    /// Who sends video under which stream id.
    video_users: HashMap<u32, Id>,
    video_in: HashMap<u32, VideoInbound>,
    /// The stream ids the server gave this client's video and its
    /// retransmissions.
    own_video: Option<(u32, u32)>,
    want_video: bool,
    sending: Option<VideoOut>,
}

/// The receiving side of one video stream. Decoding runs on a thread of
/// its own; it ends when this is dropped.
struct VideoInbound {
    depacketizer: Depacketizer,
    frames: std::sync::mpsc::SyncSender<Vec<u8>>,
}

impl VideoInbound {
    fn start(user: Id, pictures: Pictures, events: UnboundedSender<VoiceEvent>) -> Option<Self> {
        let (frames, incoming) = std::sync::mpsc::sync_channel::<Vec<u8>>(VIDEO_QUEUE);
        let mut decoder = VideoDecoder::new().ok()?;
        std::thread::Builder::new()
            .name("rustcord-video-in".to_owned())
            .spawn(move || {
                while let Ok(frame) = incoming.recv() {
                    // A frame the decoder rejects is skipped; the picture
                    // repairs itself with the next keyframe.
                    if let Ok(Some(picture)) = decoder.decode(&frame)
                        && pictures.put(user, picture)
                        && events
                            .send(VoiceEvent::PictureReady { user_id: user })
                            .is_err()
                    {
                        return;
                    }
                }
            })
            .ok()?;
        Some(Self {
            depacketizer: Depacketizer::new(),
            frames,
        })
    }
}

/// The sending side of the client's own video.
struct VideoOut {
    shape: VideoShape,
    started: Instant,
    sequence: u16,
    last_timestamp: u32,
    packets: u32,
    bytes: u32,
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
        let capture = !self.params.listen_only;
        let opened = tokio::task::spawn_blocking(move || {
            AudioIo::start(mixer, frames, problems, input, output, capture)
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
                    self.send_report().await;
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
                        let commands = self.on_control(control).await;
                        self.send_all(&mut socket, commands).await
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

    async fn on_control(&mut self, control: Control) -> Vec<Command> {
        match control {
            Control::WantVideo(wanted) => {
                if self.want_video != wanted {
                    self.want_video = wanted;
                    return self.wants();
                }
            }
            Control::Video(shape) => {
                self.sending = shape.map(|shape| VideoOut {
                    shape,
                    started: Instant::now(),
                    sequence: 0,
                    last_timestamp: 0,
                    packets: 0,
                    bytes: 0,
                });
                return self.announce_video();
            }
            Control::VideoFrame(frame) => self.send_video(&frame).await,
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
            Control::UserGains(gains) => self.user_gains = gains,
            Control::NoiseSuppression(on) => {
                if !on {
                    self.denoiser = None;
                } else if self.denoiser.is_none() {
                    self.denoiser = Some(crate::denoise::Denoiser::default());
                }
            }
            Control::Threshold(threshold) => self.threshold_db = threshold,
            Control::InputVolume(volume) => self.input_volume = volume,
            Control::Devices { input, output } => {
                self.params.input_device = input;
                self.params.output_device = output;
                self.fallback = Fallback::default();
                self.open_audio().await;
            }
            Control::Stop => {}
        }
        Vec::new()
    }

    /// Tells the server which of the others' video to send. Audio is
    /// always wanted; each video stream is switched on or off by its id.
    fn wants(&self) -> Vec<Command> {
        if self.media.is_none() {
            return Vec::new();
        }
        let quality = if self.want_video { 100 } else { 0 };
        let mut streams: Vec<(u32, u8)> = self
            .video_users
            .keys()
            .map(|ssrc| (*ssrc, quality))
            .collect();
        streams.sort_unstable();
        vec![Command::MediaSinkWants { any: 100, streams }]
    }

    /// Tells the server about the client's own video, on or off.
    fn announce_video(&self) -> Vec<Command> {
        let (Some(media), Some((video_ssrc, rtx_ssrc))) = (&self.media, self.own_video) else {
            return Vec::new();
        };
        vec![Command::Video {
            audio_ssrc: media.ssrc,
            video_ssrc,
            rtx_ssrc,
            shape: self.sending.as_ref().map(|out| out.shape),
        }]
    }

    /// Sends one encoded frame of the client's own video.
    async fn send_video(&mut self, frame: &[u8]) {
        let (Some(media), Some((ssrc, _)), Some(out)) =
            (&mut self.media, self.own_video, &mut self.sending)
        else {
            return;
        };
        // Like audio: what cannot be encrypted yet is not sent at all. The
        // viewers then need a frame that stands on its own.
        let Some(frame) = self.dave.encrypt_video(frame) else {
            self.keyframe_wanted.store(true, Ordering::Relaxed);
            return;
        };
        let timestamp = (out.started.elapsed().as_micros() * 9 / 100) as u32;
        out.last_timestamp = timestamp;
        let payloads = h264::packetize(&frame);
        let last = payloads.len().saturating_sub(1);
        for (index, payload) in payloads.iter().enumerate() {
            out.sequence = out.sequence.wrapping_add(1);
            let packet = media.transport.seal_video(
                H264_PAYLOAD_TYPE,
                index == last,
                out.sequence,
                timestamp,
                ssrc,
                payload,
            );
            out.packets = out.packets.wrapping_add(1);
            out.bytes = out.bytes.wrapping_add(payload.len() as u32);
            let _ = media.udp.send(&packet).await;
        }
    }

    /// The periodic sender report for the client's own video.
    async fn send_report(&mut self) {
        let (Some(media), Some((ssrc, _)), Some(out)) =
            (&mut self.media, self.own_video, &self.sending)
        else {
            return;
        };
        if out.packets == 0 {
            return;
        }
        // Seconds since 1900 in the upper half, the fraction in the lower.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let ntp = ((now.as_secs() + 2_208_988_800) << 32)
            | ((u64::from(now.subsec_nanos()) << 32) / 1_000_000_000);
        let timestamp = (out.started.elapsed().as_micros() * 9 / 100) as u32;
        let report =
            media
                .transport
                .seal_sender_report(ssrc, ntp, timestamp, out.packets, out.bytes);
        let _ = media.udp.send(&report).await;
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
                video,
            } => {
                self.own_video = video;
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
                let mut commands = self.dave.on_session_description(dave_version);
                commands.extend(self.wants());
                if self.sending.is_some() {
                    commands.extend(self.announce_video());
                }
                commands
            }
            Message::Video {
                user_id,
                audio_ssrc,
                video_ssrc,
            } => {
                if audio_ssrc != 0 {
                    self.users.insert(audio_ssrc, user_id);
                }
                let previous = self
                    .video_users
                    .iter()
                    .find(|(_, user)| **user == user_id)
                    .map(|(ssrc, _)| *ssrc);
                let now = (video_ssrc != 0).then_some(video_ssrc);
                if previous != now {
                    if let Some(previous) = previous {
                        self.video_users.remove(&previous);
                        self.video_in.remove(&previous);
                    }
                    if let Some(now) = now {
                        self.video_users.insert(now, user_id);
                    }
                    self.pictures.take(user_id);
                    self.emit(VoiceEvent::Video {
                        user_id,
                        on: now.is_some(),
                    });
                }
                self.wants()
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
        let had_video = self.video_users.values().any(|owner| *owner == user);
        self.video_users.retain(|_, owner| *owner != user);
        self.video_in
            .retain(|ssrc, _| self.video_users.contains_key(ssrc));
        if had_video {
            self.pictures.take(user);
            self.emit(VoiceEvent::Video {
                user_id: user,
                on: false,
            });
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
        if self.media.is_none() || self.params.listen_only {
            return Ok(());
        }
        let amplified;
        let frame = if (self.input_volume - 1.0).abs() < 0.01 {
            frame
        } else {
            amplified = amplify(frame, self.input_volume);
            &amplified
        };
        let mut cleaned;
        let frame = match &mut self.denoiser {
            Some(denoiser) => {
                cleaned = *frame;
                denoiser.process(&mut cleaned);
                &cleaned
            }
            None => frame,
        };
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
        if packet.len() < rtp::HEADER_LEN {
            return Vec::new();
        }
        if rtp::is_rtcp(packet) {
            // Payload-specific feedback 1 and 4 are a viewer asking, through
            // the server, for a frame that stands on its own. Both the kind
            // and the request are readable without decrypting.
            if packet[1] == 206 && matches!(packet[0] & 0x1f, 1 | 4) {
                self.keyframe_wanted.store(true, Ordering::Relaxed);
            }
            return Vec::new();
        }
        let Ok((header, body)) = media.transport.open(packet) else {
            return Vec::new();
        };
        if header.payload_type == H264_PAYLOAD_TYPE {
            return self.on_video_packet(&header, &body);
        }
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
        if let Some(gain) = self.user_gains.get(&user.0) {
            crate::mixer::scale(&mut pcm, gain.clamp(0.0, 2.0));
        }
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

impl Call {
    /// One decrypted packet of someone's video.
    fn on_video_packet(&mut self, header: &rtp::Header, payload: &[u8]) -> Vec<Command> {
        if !self.want_video {
            return Vec::new();
        }
        let Some(user) = self.video_users.get(&header.ssrc).copied() else {
            return Vec::new();
        };
        let inbound = match self.video_in.entry(header.ssrc) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let Some(inbound) =
                    VideoInbound::start(user, self.pictures.clone(), self.events.clone())
                else {
                    return Vec::new();
                };
                entry.insert(inbound)
            }
        };
        let Some(assembled) =
            inbound
                .depacketizer
                .push(header.sequence, header.timestamp, header.marker, payload)
        else {
            return Vec::new();
        };
        let (frame, commands) = self.dave.decrypt_video(user.0, &assembled.data);
        match frame {
            Some(frame) => {
                if inbound.frames.try_send(frame).is_err() {
                    // The decoder cannot keep up. Frames build on each
                    // other, so after dropping one the next keyframe is
                    // the place to pick up again.
                    inbound.depacketizer = Depacketizer::new();
                }
            }
            None => inbound.depacketizer = Depacketizer::new(),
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
