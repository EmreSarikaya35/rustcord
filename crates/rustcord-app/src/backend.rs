//! The network side of the app.
//!
//! The UI thread never waits on the network. It sends [`Command`]s here and
//! receives [`BackendEvent`]s back. Everything runs on one shared tokio
//! runtime with two worker threads.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gpui_kit::RenderImage;
use rustcord_proto::Id;
use rustcord_proto::client::{ClientProperties, DEFAULT_BUILD_NUMBER};
use rustcord_proto::gateway::conn::{
    Backoff, DEFAULT_HANDSHAKE_TIMEOUT, GatewayConfig, GatewayUpdate, connect,
};
use rustcord_proto::gateway::{Identify, Outgoing, StreamKey};
use rustcord_proto::model::{Channel, Emoji, Message};
use rustcord_proto::remote_auth;
use rustcord_proto::rest::{self, Client, CreateMessage, Login, RestError, SearchPage, Upload};
use rustcord_voice::{Content, Devices, Picture, VoiceEvent, VoiceHandle, VoiceParams};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::capture::{self, Capture};
use crate::config::{Endpoints, Settings};
use crate::i18n::{fill, t};
use crate::images;
use crate::voice::{Coordinator, Effect, MicGate, Target, VoicePrefs};

/// Messages fetched when a channel is opened or scrolled back.
pub const PAGE_SIZE: u8 = 50;

/// Pictures downloaded at the same time.
const IMAGE_CONCURRENCY: usize = 8;

/// How long read receipts are gathered before they are sent. A busy channel
/// so costs one request now and then instead of one per message, and
/// marking a whole server read costs one instead of one per channel.
const ACK_DELAY: Duration = Duration::from_millis(1200);

/// How long a new order of the server bar waits before it is sent, so that
/// several drags in a row cost one request.
const FOLDERS_DELAY: Duration = Duration::from_millis(1500);

/// Friend requests allowed within [`FRIEND_REQUEST_WINDOW`]. Many in a row
/// are what Discord's spam detection looks for first.
const FRIEND_REQUEST_LIMIT: usize = 5;
const FRIEND_REQUEST_WINDOW: Duration = Duration::from_secs(300);

/// Conversations opened with new people within [`NEW_DM_WINDOW`].
const NEW_DM_LIMIT: usize = 10;
const NEW_DM_WINDOW: Duration = Duration::from_secs(600);

/// Remembers when something was done, to refuse it when done too often.
#[derive(Debug, Default)]
struct Pace(Mutex<std::collections::VecDeque<std::time::Instant>>);

impl Pace {
    /// Counts one more unless `limit` were already counted within `window`.
    fn allow(&self, limit: usize, window: Duration) -> bool {
        let now = std::time::Instant::now();
        let mut times = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while times
            .front()
            .is_some_and(|at| now.duration_since(*at) >= window)
        {
            times.pop_front();
        }
        if times.len() >= limit {
            return false;
        }
        times.push_back(now);
        true
    }
}

fn too_fast() -> BackendEvent {
    BackendEvent::ActionFailed(
        t("You are doing that very quickly. Wait a few minutes: many of these in a row can get an account flagged.")
            .into(),
    )
}

/// Sends the gathered read receipts: one request for one channel, one for
/// every hundred otherwise.
fn flush_acks(acks: &mut HashMap<Id, Id>, context: &Arc<Context>) {
    let acks: Vec<(Id, Id)> = acks.drain().collect();
    if acks.is_empty() {
        return;
    }
    let context = context.clone();
    tokio::spawn(async move {
        // Best effort: a failed read receipt is not worth surfacing.
        if let [(channel, message)] = acks[..] {
            let _ = context.rest.ack_message(channel, message).await;
            return;
        }
        for chunk in acks.chunks(rest::MAX_BULK_ACK) {
            if context.rest.ack_bulk(chunk).await.is_err() {
                break;
            }
        }
    });
}

/// Largest file that can be attached, in bytes.
pub const MAX_UPLOAD: u64 = 25 * 1024 * 1024;

// Commands are short-lived and handled one at a time, so the size of the
// largest variant does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Command {
    /// Save the order of the server bar in the account's settings.
    SaveGuildFolders(rustcord_proto::folders::GuildFolders),
    /// Fetch the newest page of a channel.
    OpenChannel(Id),
    /// Fetch the page before the given message.
    LoadOlder {
        channel: Id,
        before: Id,
    },
    /// Fetch the messages around one, to jump to it.
    LoadAround {
        channel: Id,
        message: Id,
    },
    Send {
        channel: Id,
        content: String,
        nonce: String,
        reply_to: Option<Id>,
        attachments: Vec<PathBuf>,
        stickers: Vec<Id>,
        /// Reply without notifying the author replied to.
        silent_reply: bool,
        /// Forward this message (its channel, its id).
        forward: Option<(Id, Id)>,
    },
    VotePoll {
        channel: Id,
        message: Id,
        answers: Vec<u32>,
    },
    /// Closes a direct conversation or leaves a group.
    CloseDm(Id),
    CreateGroup(Vec<Id>),
    AddRecipients {
        channel: Id,
        users: Vec<Id>,
    },
    RenameGroup {
        channel: Id,
        name: String,
    },
    FetchNote(Id),
    SetNote {
        user: Id,
        note: String,
    },
    /// Saves the status and custom status in the account's settings.
    SaveStatus(rustcord_proto::status::StatusSettings),
    Edit {
        channel: Id,
        message: Id,
        content: String,
    },
    Delete {
        channel: Id,
        message: Id,
    },
    Ack {
        channel: Id,
        message: Id,
    },
    Typing(Id),
    React {
        channel: Id,
        message: Id,
        emoji: Emoji,
        add: bool,
    },
    Pin {
        channel: Id,
        message: Id,
        pinned: bool,
    },
    LoadPins(Id),
    LoadMentions,
    LoadConnections,
    /// The games of a user's board.
    LoadGames(Id, Vec<Id>),
    /// What the GIF picker shows first, in this language.
    LoadGifs(String),
    SearchGifs {
        query: String,
        locale: String,
    },
    LoadStickerPacks(String),
    Search {
        guild: Option<Id>,
        channel: Option<Id>,
        /// The text of the search box, to match the answer with.
        query: String,
        filters: rest::SearchFilters,
    },
    OpenDm(Id),
    SetMuted {
        guild: Option<Id>,
        channel: Option<Id>,
        muted: bool,
        /// For how many seconds; none for "until turned off".
        seconds: Option<u32>,
    },
    /// Changes the named notification settings of a server, or of direct
    /// messages.
    NotifySettings {
        guild: Option<Id>,
        patch: serde_json::Value,
    },
    SetNick {
        guild: Id,
        nick: Option<String>,
    },
    /// A moderator mutes, deafens, moves or disconnects someone in voice.
    EditVoice {
        guild: Id,
        user: Id,
        patch: serde_json::Value,
    },
    /// Asks for the user's own "about me" and pronouns.
    /// A user's profile, as seen from a server if one is given.
    FetchProfile(Id, Option<Id>),
    SaveProfile {
        /// `None` leaves the display name as it is.
        name: Option<Option<String>>,
        bio: String,
        pronouns: String,
    },
    LeaveGuild(Id),
    /// Something only people with the right permissions may do in a server.
    Manage(Manage),
    /// Asks who is banned from a server.
    FetchBans(Id),
    FetchAuditLog(Id),
    SetFriend {
        user: Id,
        friend: bool,
    },
    Block(Id),
    /// Sends a friend request to a username.
    AddFriend(String),
    FetchImage {
        url: String,
        max_width: u32,
        max_height: u32,
    },
    /// Send a frame over the gateway.
    Gateway(Outgoing),
    JoinVoice(Target),
    /// Join the call of a private channel and ring the others.
    StartCall(Id),
    LeaveVoice,
    /// The user muted or deafened themselves.
    VoiceFlags {
        muted: bool,
        deafened: bool,
    },
    /// What held keys do to the microphone.
    MicGate(MicGate),
    VoicePrefs(VoicePrefs),
    ListAudioDevices,
    /// Sent by the backend to itself when the wait after a removal is over.
    VoiceWaitOver,
    /// Whether the others' cameras are looked at, so that their video is
    /// only received while it is shown.
    WantVideo(bool),
    /// Turns the user's camera on or off in the call.
    Camera(bool),
    /// Starts or stops sharing the user's screen in the call.
    ShareScreen(bool),
    /// Starts watching the screen this person shares.
    WatchStream(Id),
    /// Stops watching the screen this person shares.
    StopStream(Id),
    /// Sent by the backend to itself when a camera or screen was opened,
    /// or could not be.
    CaptureOpened {
        kind: capture::Kind,
        result: Result<Capture, String>,
    },
}

/// Whose moving pictures: someone's camera in the call, or the screen they
/// share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoSource {
    Camera(Id),
    Screen(Id),
}

/// The newest picture of every video source, ready to draw.
///
/// The network side puts pictures in and announces each with
/// [`BackendEvent::PictureReady`], unless the one before is still waiting;
/// the window takes them out when it gets to it. A window that is busy or
/// hidden so skips pictures instead of queueing them up.
#[derive(Clone, Default)]
pub struct VideoFrames(Arc<Mutex<HashMap<VideoSource, Arc<RenderImage>>>>);

impl VideoFrames {
    /// Stores a picture; `true` when the window has to be told.
    fn put(&self, source: VideoSource, picture: Picture) -> bool {
        // The decoder has let go of the picture, so its bytes are usually
        // taken over without a copy.
        let bytes = Arc::try_unwrap(picture.bgra).unwrap_or_else(|shared| (*shared).clone());
        let Some(image) = image::RgbaImage::from_raw(picture.width, picture.height, bytes) else {
            return false;
        };
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(image)]));
        match self.0.lock() {
            Ok(mut slots) => slots.insert(source, image).is_none(),
            Err(_) => false,
        }
    }

    pub fn take(&self, source: VideoSource) -> Option<Arc<RenderImage>> {
        self.0.lock().ok()?.remove(&source)
    }

    fn forget(&self, source: VideoSource) {
        if let Ok(mut slots) = self.0.lock() {
            slots.remove(&source);
        }
    }
}

/// What became of a shared screen the user asked to watch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamState {
    Connecting,
    Live,
    /// Over; the text is Discord's reason, empty when the user stopped it.
    Ended(String),
}

/// Changes to a server, its channels and its members.
#[derive(Clone, Debug)]
pub enum Manage {
    EditChannel {
        channel: Id,
        body: serde_json::Value,
    },
    CreateChannel {
        guild: Id,
        body: serde_json::Value,
    },
    DeleteChannel(Id),
    CreateRole(Id),
    /// Creates a server with this name.
    CreateGuild(String),
    Unban {
        guild: Id,
        user: Id,
    },
    /// What a role or a member is allowed and denied in one channel.
    Overwrite {
        channel: Id,
        target: Id,
        member: bool,
        allow: u64,
        deny: u64,
    },
    ClearOverwrite {
        channel: Id,
        target: Id,
    },
    EditRole {
        guild: Id,
        role: Id,
        body: serde_json::Value,
    },
    DeleteRole {
        guild: Id,
        role: Id,
    },
    /// Asks for an invite link to a channel.
    Invite(Id),
    EditGuild {
        guild: Id,
        body: serde_json::Value,
    },
    Role {
        guild: Id,
        user: Id,
        role: Id,
        has: bool,
    },
    /// Sets another member's nickname; `None` removes it.
    Nick {
        guild: Id,
        user: Id,
        nick: Option<String>,
    },
    /// Times a member out until the given ISO 8601 time; `None` ends it.
    Timeout {
        guild: Id,
        user: Id,
        until: Option<String>,
    },
    Kick {
        guild: Id,
        user: Id,
    },
    Ban {
        guild: Id,
        user: Id,
    },
}

#[derive(Debug)]
pub enum BackendEvent {
    /// The code of an invite that was asked for.
    Invite(String),
    /// A friend request to this username went out.
    FriendRequested(String),
    Bans {
        guild: Id,
        bans: Result<Vec<rustcord_proto::rest::Ban>, String>,
    },
    AuditLog {
        guild: Id,
        entries: Result<Vec<rustcord_proto::rest::AuditEntry>, String>,
    },
    Gateway(Box<GatewayUpdate>),
    Latest {
        channel: Id,
        result: Result<Vec<Message>, String>,
    },
    Older {
        channel: Id,
        result: Result<Vec<Message>, String>,
    },
    Around {
        channel: Id,
        message: Id,
        result: Result<Vec<Message>, String>,
    },
    /// The outcome of sending the message with this nonce.
    Sent {
        nonce: String,
        error: Option<String>,
    },
    Pins {
        channel: Id,
        result: Result<Vec<Message>, String>,
    },
    Mentions(Result<Vec<Message>, String>),
    Connections(Result<Vec<rustcord_proto::rest::Connection>, String>),
    Games {
        user: Id,
        games: Vec<rustcord_proto::rest::Game>,
    },
    GifsTrending(Result<rustcord_proto::rest::GifTrending, String>),
    Gifs {
        query: String,
        result: Result<Vec<rustcord_proto::rest::Gif>, String>,
    },
    StickerPacks(Result<Vec<rustcord_proto::rest::StickerPack>, String>),
    SearchResults {
        query: String,
        result: Result<SearchPage, String>,
    },
    DmOpened(Result<Box<Channel>, String>),
    /// The private note kept about a user.
    Note {
        user: Id,
        note: String,
    },
    Image {
        url: String,
        image: Option<Arc<RenderImage>>,
    },
    /// An action failed; the text is fit to show to the user.
    ActionFailed(String),
    /// Whether Discord took the new order of the server bar.
    GuildFoldersSaved(Result<(), String>),
    /// The user's own "about me" and pronouns arrived.
    Profile(rustcord_proto::rest::Profile),
    ProfileSaved,
    /// A call is being joined.
    VoiceJoining(Target),
    Voice(VoiceEvent),
    AudioDevices(Devices),
    /// A new picture waits in [`Backend::frames`].
    PictureReady(VideoSource),
    /// News about the shared screen of `user` that the user watches.
    Stream {
        user: Id,
        state: StreamState,
    },
    /// The user's own camera or screen share went on or off; `error` says
    /// why it could not be turned on.
    Capture {
        kind: capture::Kind,
        on: bool,
        error: Option<String>,
    },
}

/// Handle to the network tasks of one login. Dropping it disconnects.
pub struct Backend {
    commands: UnboundedSender<Command>,
    /// Where the pictures of cameras and shared screens wait to be drawn.
    pub frames: VideoFrames,
}

impl Backend {
    pub fn send(&self, command: Command) {
        // The task only stops when this handle is dropped.
        let _ = self.commands.send(command);
    }
}

pub(crate) fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("rustcord-net")
            .build()
            .expect("the network runtime starts")
    })
}

pub fn properties(settings: &Settings) -> ClientProperties {
    ClientProperties::web(
        settings
            .client_build_number
            .or(settings.detected_build_number)
            .unwrap_or(DEFAULT_BUILD_NUMBER),
        &settings.locale,
    )
}

/// How long the gateway gets to explain why the voice server let go.
const VOICE_REMOVAL_WAIT: Duration = Duration::from_secs(4);

/// Looks up the official client's current build number when the remembered
/// one is older than a day, so the client never reports a stale build.
/// Waits two seconds at most; without an answer the old number stays and
/// the next try is hours away.
pub fn refresh_build_number(settings: &mut Settings) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    if !settings.should_detect_build(now) {
        return;
    }
    // Remember the try first: if the page cannot be read, the next start
    // must not wait for it again.
    settings.detect_build_tried_at = now;
    settings.save();
    let properties = properties(settings);
    let detected = runtime().block_on(async {
        let lookup =
            rustcord_proto::client::detect_build_number("https://discord.com", &properties);
        tokio::time::timeout(Duration::from_secs(2), lookup)
            .await
            .ok()
            .flatten()
    });
    if let Some(number) = detected {
        settings.detected_build_number = Some(number);
        settings.detected_build_at = now;
        settings.save();
    }
}

/// What a password login step led to.
pub enum LoginOutcome {
    Token(String),
    NeedsCode { ticket: String },
    Failed(String),
}

fn login_outcome(result: Result<Login, RestError>) -> LoginOutcome {
    match result {
        Ok(Login::Token(token)) => LoginOutcome::Token(token),
        Ok(Login::MfaRequired { ticket }) => LoginOutcome::NeedsCode { ticket },
        Err(RestError::Unauthorized) => {
            LoginOutcome::Failed(t("Wrong email, password or code.").into())
        }
        Err(RestError::CaptchaRequired) => LoginOutcome::Failed(
            t("Discord asks for a captcha here. Log in with the QR code instead.").into(),
        ),
        Err(error) => LoginOutcome::Failed(describe(error)),
    }
}

/// Logs in with email and password. The receiver resolves on any executor.
pub fn login(
    endpoints: &Endpoints,
    settings: &Settings,
    email: String,
    password: String,
) -> oneshot::Receiver<LoginOutcome> {
    let (sender, receiver) = oneshot::channel();
    let (api, properties) = (endpoints.api.clone(), properties(settings));
    runtime().spawn(async move {
        let result = rest::login(&api, &properties, &email, &password).await;
        let _ = sender.send(login_outcome(result));
    });
    receiver
}

/// Finishes a login with an authenticator code.
pub fn login_code(
    endpoints: &Endpoints,
    settings: &Settings,
    ticket: String,
    code: String,
) -> oneshot::Receiver<LoginOutcome> {
    let (sender, receiver) = oneshot::channel();
    let (api, properties) = (endpoints.api.clone(), properties(settings));
    runtime().spawn(async move {
        let result = rest::login_totp(&api, &properties, &ticket, &code).await;
        let _ = sender.send(login_outcome(result));
    });
    receiver
}

/// Starts a login by QR code. Its steps arrive on the receiver; aborting
/// the handle abandons it.
pub fn qr_login(
    endpoints: &Endpoints,
    settings: &Settings,
) -> (
    mpsc::Receiver<remote_auth::Update>,
    tokio::task::AbortHandle,
) {
    let (sender, receiver) = mpsc::channel(8);
    let config = remote_auth::Config {
        gateway_url: endpoints.remote_auth.clone(),
        api_url: endpoints.api.clone(),
        properties: properties(settings),
    };
    let task = runtime().spawn(remote_auth::run(config, sender));
    (receiver, task.abort_handle())
}

pub fn start(
    token: String,
    endpoints: &Endpoints,
    settings: &Settings,
) -> Result<(Backend, UnboundedReceiver<BackendEvent>), String> {
    let properties = properties(settings);
    let timezone = iana_time_zone::get_timezone().ok();
    let rest = Client::with_properties(&token, &endpoints.api, &properties, timezone.as_deref())
        .map_err(|error| error.to_string())?;

    let mut coordinator = Coordinator::new(settings.voice_prefs());
    coordinator.set_flags(settings.self_mute, settings.self_deaf);

    let (commands, mut command_rx) = unbounded_channel::<Command>();
    // A weak sender, so that timers do not keep the backend alive.
    let own_commands = commands.downgrade();
    let (events, event_rx) = unbounded_channel::<BackendEvent>();
    let frames = VideoFrames::default();
    let task_frames = frames.clone();
    let config = GatewayConfig {
        url: endpoints.gateway.clone(),
        identify: Identify::new(token, properties),
        backoff: Backoff::default(),
        handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
    };

    runtime().spawn(async move {
        let context = Arc::new(Context {
            rest,
            events,
            image_slots: Semaphore::new(IMAGE_CONCURRENCY),
            friend_requests: Pace::default(),
            new_dms: Pace::default(),
        });
        // Read receipts wait here for a moment, newest message per channel.
        let mut acks: HashMap<Id, Id> = HashMap::new();
        let mut ack_timer: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;
        let mut folders: Option<rustcord_proto::folders::GuildFolders> = None;
        let mut folders_timer: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;
        let (mut gateway, handle) = connect(config);
        let mut gateway_open = true;
        let (voice_events, mut voice_event_rx) = unbounded_channel::<(u64, VoiceEvent)>();
        let (stream_events, mut stream_event_rx) =
            unbounded_channel::<(StreamKey, u64, VoiceEvent)>();
        let mut voice = VoiceRunner {
            coordinator,
            call: None,
            generation: 0,
            events: voice_events,
            want_video: false,
            camera: None,
            screen: None,
            streams: HashMap::new(),
            stream_events,
            frames: task_frames,
            ui: context.events.clone(),
        };
        loop {
            let effects = tokio::select! {
                update = gateway.recv(), if gateway_open => match update {
                    Some(update) => {
                        let effects = match &update {
                            GatewayUpdate::Event(event) => voice.coordinator.on_gateway(event),
                            GatewayUpdate::Status(_) => Vec::new(),
                        };
                        let event = BackendEvent::Gateway(Box::new(update));
                        if context.events.send(event).is_err() {
                            break;
                        }
                        effects
                    }
                    // The gateway stopped for good; keep serving HTTP until
                    // the UI lets go.
                    None => {
                        gateway_open = false;
                        Vec::new()
                    }
                },
                Some((generation, event)) = voice_event_rx.recv() => {
                    // Events of a connection that was replaced are stale.
                    if generation != voice.generation {
                        continue;
                    }
                    match event {
                        VoiceEvent::Ended(reason) => {
                            voice.call = None;
                            voice.stop_camera(None);
                            voice.coordinator.on_ended(reason)
                        }
                        VoiceEvent::PictureReady { user_id } => {
                            let picture = voice
                                .call
                                .as_ref()
                                .and_then(|call| call.pictures().take(user_id));
                            if let Some(picture) = picture {
                                voice.show(VideoSource::Camera(user_id), picture);
                            }
                            Vec::new()
                        }
                        event => {
                            if event == VoiceEvent::Connected {
                                voice.coordinator.on_connected();
                            }
                            let _ = context.events.send(BackendEvent::Voice(event));
                            Vec::new()
                        }
                    }
                }
                Some((key, generation, event)) = stream_event_rx.recv() => {
                    if voice.streams.get(&key).is_none_or(|stream| stream.generation != generation) {
                        continue;
                    }
                    match event {
                        VoiceEvent::Connected => {
                            let _ = context.events.send(BackendEvent::Stream {
                                user: key.user_id,
                                state: StreamState::Live,
                            });
                            Vec::new()
                        }
                        VoiceEvent::PictureReady { user_id } => {
                            let picture = voice
                                .streams
                                .get(&key)
                                .and_then(|stream| stream.handle.pictures().take(user_id));
                            if let Some(picture) = picture {
                                voice.show(VideoSource::Screen(key.user_id), picture);
                            }
                            Vec::new()
                        }
                        VoiceEvent::Ended(reason) => {
                            voice.streams.remove(&key);
                            voice.coordinator.on_stream_ended(key, &reason)
                        }
                        _ => Vec::new(),
                    }
                }
                () = async {
                    match &mut ack_timer {
                        Some(timer) => timer.await,
                        None => std::future::pending().await,
                    }
                } => {
                    ack_timer = None;
                    flush_acks(&mut acks, &context);
                    Vec::new()
                }
                () = async {
                    match &mut folders_timer {
                        Some(timer) => timer.await,
                        None => std::future::pending().await,
                    }
                } => {
                    folders_timer = None;
                    if let Some(folders) = folders.take() {
                        let context = context.clone();
                        tokio::spawn(async move {
                            let result = context.rest.set_guild_folders(&folders).await;
                            let _ = context.events.send(BackendEvent::GuildFoldersSaved(
                                result.map_err(describe),
                            ));
                        });
                    }
                    Vec::new()
                }
                command = command_rx.recv() => match command {
                    Some(Command::SaveGuildFolders(new)) => {
                        // Only the newest order is worth sending.
                        folders = Some(new);
                        folders_timer = Some(Box::pin(tokio::time::sleep(FOLDERS_DELAY)));
                        Vec::new()
                    }
                    Some(Command::Ack { channel, message }) => {
                        let newest = acks.entry(channel).or_insert(message);
                        if message.0 > newest.0 {
                            *newest = message;
                        }
                        if ack_timer.is_none() {
                            ack_timer = Some(Box::pin(tokio::time::sleep(ACK_DELAY)));
                        }
                        Vec::new()
                    }
                    Some(Command::WantVideo(wanted)) => {
                        voice.want_video = wanted;
                        if let Some(call) = &voice.call {
                            call.set_video_wanted(wanted);
                        }
                        Vec::new()
                    }
                    Some(Command::Camera(true)) => {
                        if voice.call.is_some() && voice.camera.is_none() {
                            voice.open(capture::Kind::Camera, own_commands.clone());
                        }
                        Vec::new()
                    }
                    Some(Command::Camera(false)) => {
                        voice.stop_camera(None);
                        voice.coordinator.set_camera(false)
                    }
                    Some(Command::ShareScreen(true)) => {
                        if voice.call.is_some() && voice.screen.is_none() {
                            voice.open(capture::Kind::Screen, own_commands.clone());
                        }
                        Vec::new()
                    }
                    Some(Command::ShareScreen(false)) => match voice.coordinator.me() {
                        Some(me) => {
                            voice.stop_screen(None);
                            voice.coordinator.stop_stream(me)
                        }
                        None => Vec::new(),
                    },
                    Some(Command::WatchStream(user)) => {
                        let effects = voice.coordinator.watch(user);
                        if !effects.is_empty() {
                            let _ = context.events.send(BackendEvent::Stream {
                                user,
                                state: StreamState::Connecting,
                            });
                        }
                        effects
                    }
                    Some(Command::StopStream(user)) => voice.coordinator.stop_stream(user),
                    Some(Command::CaptureOpened { kind, result }) => voice.on_capture_opened(kind, result),
                    Some(Command::Gateway(frame)) => {
                        handle.send(frame);
                        Vec::new()
                    }
                    Some(Command::JoinVoice(target)) => voice.coordinator.join(target),
                    Some(Command::StartCall(channel)) => {
                        tokio::spawn(run(Command::StartCall(channel), context.clone()));
                        voice.coordinator.join(Target { guild: None, channel })
                    }
                    Some(Command::LeaveVoice) => voice.coordinator.leave(),
                    Some(Command::VoiceWaitOver) => voice.coordinator.on_wait_over(),
                    Some(Command::VoiceFlags { muted, deafened }) => {
                        let effects = voice.coordinator.set_flags(muted, deafened);
                        if let Some(call) = &voice.call {
                            call.set_muted(voice.coordinator.mic_muted());
                            call.set_deafened(deafened);
                        }
                        effects
                    }
                    Some(Command::MicGate(gate)) => {
                        voice.coordinator.set_gate(gate);
                        if let Some(call) = &voice.call {
                            call.set_muted(voice.coordinator.mic_muted());
                            call.set_threshold_db(voice.coordinator.mic_threshold_db());
                        }
                        Vec::new()
                    }
                    Some(Command::VoicePrefs(prefs)) => {
                        if let Some(call) = &voice.call {
                            let old = &voice.coordinator.prefs;
                            if (&old.input_device, &old.output_device) != (&prefs.input_device, &prefs.output_device) {
                                call.set_devices(prefs.input_device.clone(), prefs.output_device.clone());
                            }
                            call.set_output_volume(prefs.output_volume);
                            call.set_user_gains(prefs.user_gains.clone());
                            call.set_noise_suppression(prefs.noise_suppression);
                            call.set_input_volume(prefs.input_volume);
                        }
                        voice.coordinator.prefs = prefs;
                        if let Some(call) = &voice.call {
                            call.set_threshold_db(voice.coordinator.mic_threshold_db());
                        }
                        Vec::new()
                    }
                    Some(command) => {
                        tokio::spawn(run(command, context.clone()));
                        Vec::new()
                    }
                    None => break,
                },
            };
            for effect in effects {
                match effect {
                    Effect::Send(frame) => handle.send(frame),
                    Effect::Connect(params) => voice.connect(*params),
                    Effect::Hangup => voice.hangup(),
                    Effect::StreamConnect { key, own, params } => {
                        voice.connect_stream(key, own, *params)
                    }
                    Effect::StreamHangup(key) => {
                        voice.streams.remove(&key);
                        if Some(key.user_id) == voice.coordinator.me() {
                            voice.stop_screen(None);
                        }
                    }
                    Effect::StreamEnded { key, reason } => {
                        voice.frames.forget(VideoSource::Screen(key.user_id));
                        if Some(key.user_id) == voice.coordinator.me() {
                            voice.stop_screen((!reason.is_empty()).then_some(reason));
                        } else {
                            let _ = context.events.send(BackendEvent::Stream {
                                user: key.user_id,
                                state: StreamState::Ended(reason),
                            });
                        }
                    }
                    Effect::Joining(target) => {
                        let _ = context.events.send(BackendEvent::VoiceJoining(target));
                    }
                    Effect::Ended(reason) => {
                        let _ = context.events.send(BackendEvent::Voice(VoiceEvent::Ended(reason)));
                    }
                    Effect::Wait => {
                        let _ = context.events.send(BackendEvent::Voice(VoiceEvent::Reconnecting));
                        let later = own_commands.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(VOICE_REMOVAL_WAIT).await;
                            if let Some(commands) = later.upgrade() {
                                let _ = commands.send(Command::VoiceWaitOver);
                            }
                        });
                    }
                }
            }
        }
    });

    Ok((Backend { commands, frames }, event_rx))
}

/// The open voice connection and what decides about it.
struct VoiceRunner {
    coordinator: Coordinator,
    call: Option<VoiceHandle>,
    /// Counts connections, to tell a current event from a stale one.
    generation: u64,
    events: UnboundedSender<(u64, VoiceEvent)>,
    want_video: bool,
    /// The user's camera, while it is on.
    camera: Option<Capture>,
    /// The user's screen, from the moment it is opened for sharing.
    screen: Option<Capture>,
    /// The connections of the shared screens being watched or sent.
    streams: HashMap<StreamKey, StreamConn>,
    stream_events: UnboundedSender<(StreamKey, u64, VoiceEvent)>,
    frames: VideoFrames,
    ui: UnboundedSender<BackendEvent>,
}

struct StreamConn {
    handle: VoiceHandle,
    generation: u64,
}

impl VoiceRunner {
    fn connect(&mut self, params: VoiceParams) {
        self.generation += 1;
        let generation = self.generation;
        let (events, mut received) = unbounded_channel();
        let forward = self.events.clone();
        tokio::spawn(async move {
            while let Some(event) = received.recv().await {
                if forward.send((generation, event)).is_err() {
                    break;
                }
            }
        });
        let call = rustcord_voice::connect(params, events);
        call.set_video_wanted(self.want_video);
        call.set_user_gains(self.coordinator.prefs.user_gains.clone());
        call.set_noise_suppression(self.coordinator.prefs.noise_suppression);
        self.call = Some(call);
    }

    fn hangup(&mut self) {
        // Whatever the old connection still reports no longer matters.
        self.generation += 1;
        self.call = None;
        self.stop_camera(None);
    }

    /// Puts a picture where the window finds it and says so.
    fn show(&self, source: VideoSource, picture: Picture) {
        if self.frames.put(source, picture) {
            let _ = self.ui.send(BackendEvent::PictureReady(source));
        }
    }

    fn connect_stream(&mut self, key: StreamKey, own: bool, params: VoiceParams) {
        self.generation += 1;
        let generation = self.generation;
        let (events, mut received) = unbounded_channel();
        let forward = self.stream_events.clone();
        tokio::spawn(async move {
            while let Some(event) = received.recv().await {
                if forward.send((key, generation, event)).is_err() {
                    break;
                }
            }
        });
        let handle = rustcord_voice::connect(params, events);
        if own && let Some(screen) = &self.screen {
            match handle.start_video(screen.shape, Content::Screen) {
                Ok(input) => {
                    screen.send_to(input);
                    let _ = self.ui.send(BackendEvent::Capture {
                        kind: capture::Kind::Screen,
                        on: true,
                        error: None,
                    });
                }
                Err(error) => self.stop_screen(Some(error.to_string())),
            }
        }
        self.streams.insert(key, StreamConn { handle, generation });
    }

    /// Opens the camera or the screen off the network threads; the answer
    /// comes back as [`Command::CaptureOpened`].
    fn open(&self, kind: capture::Kind, commands: tokio::sync::mpsc::WeakUnboundedSender<Command>) {
        let Some(me) = self.coordinator.me() else {
            return;
        };
        let source = match kind {
            capture::Kind::Camera => VideoSource::Camera(me),
            capture::Kind::Screen => VideoSource::Screen(me),
        };
        let (frames, ui) = (self.frames.clone(), self.ui.clone());
        tokio::task::spawn_blocking(move || {
            let result = capture::start(kind, move |picture| {
                if frames.put(source, picture) {
                    let _ = ui.send(BackendEvent::PictureReady(source));
                }
            });
            if let Some(commands) = commands.upgrade() {
                let _ = commands.send(Command::CaptureOpened { kind, result });
            }
        });
    }

    fn on_capture_opened(
        &mut self,
        kind: capture::Kind,
        result: Result<Capture, String>,
    ) -> Vec<Effect> {
        let capture = match result {
            Ok(capture) => capture,
            Err(error) => {
                let _ = self.ui.send(BackendEvent::Capture {
                    kind,
                    on: false,
                    error: Some(error),
                });
                return Vec::new();
            }
        };
        // The call may have ended while the device was opening.
        let Some(call) = &self.call else {
            return Vec::new();
        };
        match kind {
            capture::Kind::Camera => match call.start_video(capture.shape, Content::Camera) {
                Ok(input) => {
                    capture.send_to(input);
                    self.camera = Some(capture);
                    let _ = self.ui.send(BackendEvent::Capture {
                        kind,
                        on: true,
                        error: None,
                    });
                    self.coordinator.set_camera(true)
                }
                Err(error) => {
                    self.stop_camera(Some(error.to_string()));
                    Vec::new()
                }
            },
            capture::Kind::Screen => {
                // The stream's own connection does the sending; it is
                // opened once the gateway has set the stream up.
                self.screen = Some(capture);
                self.coordinator.share()
            }
        }
    }

    fn stop_camera(&mut self, error: Option<String>) {
        if self.camera.take().is_some() || error.is_some() {
            if let Some(me) = self.coordinator.me() {
                self.frames.forget(VideoSource::Camera(me));
            }
            let _ = self.ui.send(BackendEvent::Capture {
                kind: capture::Kind::Camera,
                on: false,
                error,
            });
        }
    }

    fn stop_screen(&mut self, error: Option<String>) {
        if self.screen.take().is_some() || error.is_some() {
            if let Some(me) = self.coordinator.me() {
                self.frames.forget(VideoSource::Screen(me));
            }
            let _ = self.ui.send(BackendEvent::Capture {
                kind: capture::Kind::Screen,
                on: false,
                error,
            });
        }
    }
}

struct Context {
    rest: Client,
    events: UnboundedSender<BackendEvent>,
    image_slots: Semaphore,
    friend_requests: Pace,
    new_dms: Pace,
}

async fn run(command: Command, context: Arc<Context>) {
    let rest = &context.rest;
    let failed = |result: Result<(), RestError>| {
        result
            .err()
            .map(|error| BackendEvent::ActionFailed(describe(error)))
    };
    let event = match command {
        Command::OpenChannel(channel) => Some(BackendEvent::Latest {
            channel,
            result: rest
                .get_messages(channel, None, PAGE_SIZE)
                .await
                .map_err(describe),
        }),
        Command::LoadOlder { channel, before } => Some(BackendEvent::Older {
            channel,
            result: rest
                .get_messages(channel, Some(before), PAGE_SIZE)
                .await
                .map_err(describe),
        }),
        Command::LoadAround { channel, message } => Some(BackendEvent::Around {
            channel,
            message,
            result: rest
                .get_messages_around(channel, message, PAGE_SIZE)
                .await
                .map_err(describe),
        }),
        Command::Send {
            channel,
            content,
            nonce,
            reply_to,
            attachments,
            stickers,
            silent_reply,
            forward,
        } => {
            let error = match read_uploads(attachments).await {
                Ok(attachments) => {
                    let message = CreateMessage {
                        content,
                        nonce: Some(nonce.clone()),
                        reply_to,
                        attachments,
                        stickers,
                        silent_reply,
                        forward,
                    };
                    // The message itself arrives over the gateway.
                    rest.send_message(channel, &message)
                        .await
                        .err()
                        .map(describe)
                }
                Err(error) => Some(error),
            };
            Some(BackendEvent::Sent { nonce, error })
        }
        Command::VotePoll {
            channel,
            message,
            answers,
        } => failed(rest.vote_poll(channel, message, &answers).await),
        Command::Edit {
            channel,
            message,
            content,
        } => failed(
            rest.edit_message(channel, message, &content)
                .await
                .map(drop),
        ),
        Command::Delete { channel, message } => failed(rest.delete_message(channel, message).await),
        Command::Typing(channel) => {
            let _ = rest.trigger_typing(channel).await;
            None
        }
        Command::React {
            channel,
            message,
            emoji,
            add,
        } => failed(if add {
            rest.add_reaction(channel, message, &emoji).await
        } else {
            rest.remove_reaction(channel, message, &emoji).await
        }),
        Command::Pin {
            channel,
            message,
            pinned,
        } => failed(rest.set_pinned(channel, message, pinned).await),
        Command::LoadPins(channel) => Some(BackendEvent::Pins {
            channel,
            result: rest.get_pins(channel).await.map_err(describe),
        }),
        Command::LoadGifs(locale) => Some(BackendEvent::GifsTrending(
            rest.gifs_trending(&locale).await.map_err(describe),
        )),
        Command::SearchGifs { query, locale } => Some(BackendEvent::Gifs {
            result: rest.gifs_search(&query, &locale).await.map_err(describe),
            query,
        }),
        Command::LoadStickerPacks(locale) => Some(BackendEvent::StickerPacks(
            rest.sticker_packs(&locale).await.map_err(describe),
        )),
        Command::LoadGames(user, ids) => rest
            .games(&ids)
            .await
            .ok()
            .map(|games| BackendEvent::Games { user, games }),
        Command::LoadConnections => Some(BackendEvent::Connections(
            rest.connections().await.map_err(describe),
        )),
        Command::LoadMentions => Some(BackendEvent::Mentions(
            rest.get_mentions().await.map_err(describe),
        )),
        Command::Search {
            guild,
            channel,
            query,
            filters,
        } => Some(BackendEvent::SearchResults {
            result: rest
                .search(guild, channel, &filters, 0)
                .await
                .map_err(describe),
            query,
        }),
        Command::OpenDm(_) if !context.new_dms.allow(NEW_DM_LIMIT, NEW_DM_WINDOW) => {
            Some(too_fast())
        }
        Command::CreateGroup(_) if !context.new_dms.allow(NEW_DM_LIMIT, NEW_DM_WINDOW) => {
            Some(too_fast())
        }
        Command::CreateGroup(users) => Some(BackendEvent::DmOpened(
            rest.create_group(&users)
                .await
                .map(Box::new)
                .map_err(describe),
        )),
        Command::CloseDm(channel) => failed(rest.close_dm(channel).await),
        Command::AddRecipients { channel, users } => {
            let mut result = Ok(());
            for user in users {
                result = rest.add_recipient(channel, user).await;
                if result.is_err() {
                    break;
                }
            }
            failed(result)
        }
        Command::RenameGroup { channel, name } => failed(rest.rename_group(channel, &name).await),
        Command::FetchNote(user) => rest
            .get_note(user)
            .await
            .ok()
            .map(|note| BackendEvent::Note { user, note }),
        Command::SetNote { user, note } => failed(rest.set_note(user, &note).await),
        Command::SaveStatus(status) => failed(rest.set_status_settings(&status).await),
        Command::OpenDm(user) => Some(BackendEvent::DmOpened(
            rest.create_dm(user).await.map(Box::new).map_err(describe),
        )),
        Command::SetMuted {
            guild,
            channel,
            muted,
            seconds,
        } => {
            let until = seconds.map(|seconds| {
                let end = chrono::Utc::now() + chrono::Duration::seconds(i64::from(seconds));
                (
                    seconds,
                    end.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                )
            });
            failed(rest.set_muted(guild, channel, muted, until).await)
        }
        Command::NotifySettings { guild, patch } => {
            failed(rest.patch_guild_settings(guild, &patch).await)
        }
        Command::SetNick { guild, nick } => failed(rest.set_nick(guild, nick.as_deref()).await),
        Command::EditVoice { guild, user, patch } => {
            failed(rest.edit_member(guild, user, &patch).await)
        }
        Command::FetchProfile(user, guild) => rest
            .get_profile(user, guild)
            .await
            .ok()
            .map(BackendEvent::Profile),
        Command::SaveProfile {
            name,
            bio,
            pronouns,
        } => {
            let named = match name {
                Some(name) => rest.set_display_name(name.as_deref()).await,
                None => Ok(()),
            };
            let result = match named {
                Ok(()) => rest.set_profile(&bio, &pronouns).await,
                Err(error) => Err(error),
            };
            Some(match result {
                Ok(()) => BackendEvent::ProfileSaved,
                Err(error) => BackendEvent::ActionFailed(describe(error)),
            })
        }
        Command::LeaveGuild(guild) => failed(rest.leave_guild(guild).await),
        Command::FetchBans(guild) => Some(BackendEvent::Bans {
            guild,
            bans: rest.get_bans(guild).await.map_err(describe),
        }),
        Command::FetchAuditLog(guild) => Some(BackendEvent::AuditLog {
            guild,
            entries: rest.get_audit_log(guild).await.map_err(describe),
        }),
        Command::Manage(manage) => {
            use serde_json::json;
            match manage {
                Manage::EditChannel { channel, body } => {
                    failed(rest.edit_channel(channel, &body).await)
                }
                Manage::CreateChannel { guild, body } => {
                    failed(rest.create_channel(guild, &body).await)
                }
                Manage::DeleteChannel(channel) => failed(rest.delete_channel(channel).await),
                Manage::CreateRole(guild) => failed(rest.create_role(guild).await),
                Manage::CreateGuild(name) => failed(rest.create_guild(&name).await),
                Manage::Unban { guild, user } => match rest.unban(guild, user).await {
                    // The list is asked for again so it shows who is left.
                    Ok(()) => Some(BackendEvent::Bans {
                        guild,
                        bans: rest.get_bans(guild).await.map_err(describe),
                    }),
                    Err(error) => Some(BackendEvent::ActionFailed(describe(error))),
                },
                Manage::Overwrite {
                    channel,
                    target,
                    member,
                    allow,
                    deny,
                } => failed(
                    rest.set_overwrite(channel, target, member, allow, deny)
                        .await,
                ),
                Manage::ClearOverwrite { channel, target } => {
                    failed(rest.delete_overwrite(channel, target).await)
                }
                Manage::EditRole { guild, role, body } => {
                    failed(rest.edit_role(guild, role, &body).await)
                }
                Manage::DeleteRole { guild, role } => failed(rest.delete_role(guild, role).await),
                Manage::Invite(channel) => Some(match rest.create_invite(channel, 604_800).await {
                    Ok(code) => BackendEvent::Invite(code),
                    Err(error) => BackendEvent::ActionFailed(describe(error)),
                }),
                Manage::EditGuild { guild, body } => failed(rest.edit_guild(guild, &body).await),
                Manage::Role {
                    guild,
                    user,
                    role,
                    has,
                } => failed(rest.set_role(guild, user, role, has).await),
                Manage::Nick { guild, user, nick } => {
                    failed(rest.edit_member(guild, user, &json!({"nick": nick})).await)
                }
                Manage::Timeout { guild, user, until } => failed(
                    rest.edit_member(guild, user, &json!({"communication_disabled_until": until}))
                        .await,
                ),
                Manage::Kick { guild, user } => failed(rest.kick(guild, user).await),
                Manage::Ban { guild, user } => failed(rest.ban(guild, user, 0).await),
            }
        }
        Command::SetFriend { user, friend } => failed(rest.set_relationship(user, friend).await),
        Command::Block(user) => failed(rest.block(user).await),
        Command::AddFriend(_)
            if !context
                .friend_requests
                .allow(FRIEND_REQUEST_LIMIT, FRIEND_REQUEST_WINDOW) =>
        {
            Some(too_fast())
        }
        Command::AddFriend(name) => Some(match rest.add_friend(&name).await {
            Ok(()) => BackendEvent::FriendRequested(name),
            Err(RestError::Http(400 | 404)) => BackendEvent::ActionFailed(
                t("Hm, that didn't work. Double-check that the username is correct.").into(),
            ),
            Err(error) => BackendEvent::ActionFailed(describe(error)),
        }),
        Command::FetchImage {
            url,
            max_width,
            max_height,
        } => {
            let _slot = context.image_slots.acquire().await;
            let image = match rest.download(&url, images::MAX_DOWNLOAD).await {
                Ok(bytes) => {
                    // Decoding is CPU work; keep it off the async workers.
                    tokio::task::spawn_blocking(move || {
                        images::decode(&bytes, max_width, max_height)
                    })
                    .await
                    .ok()
                    .flatten()
                }
                Err(_) => None,
            };
            Some(BackendEvent::Image { url, image })
        }
        Command::StartCall(channel) => failed(rest.ring(channel).await),
        Command::ListAudioDevices => {
            // Asking the sound system can block for a moment.
            let devices = tokio::task::spawn_blocking(rustcord_voice::devices)
                .await
                .unwrap_or_default();
            Some(BackendEvent::AudioDevices(devices))
        }
        // Handled by the main loop, which owns the connections.
        Command::Gateway(_)
        | Command::Ack { .. }
        | Command::SaveGuildFolders(_)
        | Command::JoinVoice(_)
        | Command::LeaveVoice
        | Command::VoiceWaitOver
        | Command::VoiceFlags { .. }
        | Command::MicGate(_)
        | Command::VoicePrefs(_)
        | Command::WantVideo(_)
        | Command::Camera(_)
        | Command::ShareScreen(_)
        | Command::WatchStream(_)
        | Command::StopStream(_)
        | Command::CaptureOpened { .. } => None,
    };
    if let Some(event) = event {
        let _ = context.events.send(event);
    }
}

async fn read_uploads(paths: Vec<PathBuf>) -> Result<Vec<Upload>, String> {
    let mut uploads = Vec::with_capacity(paths.len());
    for path in paths {
        let filename = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_owned());
        let size = tokio::fs::metadata(&path)
            .await
            .map_err(|error| {
                fill(
                    t("Could not read {filename}: {error}"),
                    &[("filename", &filename), ("error", &error)],
                )
            })?
            .len();
        if size > MAX_UPLOAD {
            return Err(fill(
                t("{filename} is larger than 25 MB."),
                &[("filename", &filename)],
            ));
        }
        let bytes = tokio::fs::read(&path).await.map_err(|error| {
            fill(
                t("Could not read {filename}: {error}"),
                &[("filename", &filename), ("error", &error)],
            )
        })?;
        uploads.push(Upload { filename, bytes });
    }
    Ok(uploads)
}

/// An error message fit to show to the user.
pub fn describe(error: RestError) -> String {
    match error {
        RestError::Unauthorized => t("Your login was rejected. Log in again.").into(),
        RestError::Forbidden => t("You do not have permission to do that.").into(),
        RestError::NotFound => t("That no longer exists.").into(),
        RestError::CaptchaRequired => {
            t("A captcha is required. Complete this action in the official client.").into()
        }
        RestError::RateLimited { retry_after } => fill(
            t("Rate limited. Try again in {seconds} seconds."),
            &[("seconds", &retry_after.as_secs().max(1))],
        ),
        other => other.to_string(),
    }
}
