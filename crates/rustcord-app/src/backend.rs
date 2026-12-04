//! The network side of the app.
//!
//! The UI thread never waits on the network. It sends [`Command`]s here and
//! receives [`BackendEvent`]s back. Everything runs on one shared tokio
//! runtime with two worker threads.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gpui_kit::RenderImage;
use rustcord_proto::Id;
use rustcord_proto::client::{ClientProperties, DEFAULT_BUILD_NUMBER};
use rustcord_proto::gateway::conn::{
    Backoff, DEFAULT_HANDSHAKE_TIMEOUT, GatewayConfig, GatewayUpdate, connect,
};
use rustcord_proto::gateway::{Identify, Outgoing};
use rustcord_proto::model::{Channel, Emoji, Message};
use rustcord_proto::rest::{self, Client, CreateMessage, Login, RestError, SearchPage, Upload};
use rustcord_voice::{Devices, VoiceEvent, VoiceHandle, VoiceParams};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Semaphore, oneshot};

use crate::config::{Endpoints, Settings};
use crate::images;
use crate::voice::{Coordinator, Effect, Target, VoicePrefs};

/// Messages fetched when a channel is opened or scrolled back.
pub const PAGE_SIZE: u8 = 50;

/// Pictures downloaded at the same time.
const IMAGE_CONCURRENCY: usize = 8;

/// Largest file that can be attached, in bytes.
pub const MAX_UPLOAD: u64 = 25 * 1024 * 1024;

// Commands are short-lived and handled one at a time, so the size of the
// largest variant does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Command {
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
    },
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
    Search {
        guild: Option<Id>,
        channel: Option<Id>,
        query: String,
    },
    OpenDm(Id),
    SetMuted {
        guild: Option<Id>,
        channel: Option<Id>,
        muted: bool,
    },
    LeaveGuild(Id),
    SetFriend {
        user: Id,
        friend: bool,
    },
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
    VoicePrefs(VoicePrefs),
    ListAudioDevices,
    /// Sent by the backend to itself when the wait after a removal is over.
    VoiceWaitOver,
}

#[derive(Debug)]
pub enum BackendEvent {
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
    SearchResults {
        query: String,
        result: Result<SearchPage, String>,
    },
    DmOpened(Result<Box<Channel>, String>),
    Image {
        url: String,
        image: Option<Arc<RenderImage>>,
    },
    /// An action failed; the text is fit to show to the user.
    ActionFailed(String),
    /// A call is being joined.
    VoiceJoining(Target),
    Voice(VoiceEvent),
    AudioDevices(Devices),
}

/// Handle to the network tasks of one login. Dropping it disconnects.
pub struct Backend {
    commands: UnboundedSender<Command>,
}

impl Backend {
    pub fn send(&self, command: Command) {
        // The task only stops when this handle is dropped.
        let _ = self.commands.send(command);
    }
}

fn runtime() -> &'static Runtime {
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
            LoginOutcome::Failed("Wrong email, password or code.".into())
        }
        Err(RestError::CaptchaRequired) => LoginOutcome::Failed(
            "Discord asks for a captcha here. Log in with a token instead.".into(),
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
        });
        let (mut gateway, handle) = connect(config);
        let mut gateway_open = true;
        let (voice_events, mut voice_event_rx) = unbounded_channel::<(u64, VoiceEvent)>();
        let mut voice = VoiceRunner {
            coordinator,
            call: None,
            generation: 0,
            events: voice_events,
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
                            voice.coordinator.on_ended(reason)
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
                command = command_rx.recv() => match command {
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
                        if let Some(call) = &voice.call {
                            call.set_muted(muted || deafened);
                            call.set_deafened(deafened);
                        }
                        voice.coordinator.set_flags(muted, deafened)
                    }
                    Some(Command::VoicePrefs(prefs)) => {
                        if let Some(call) = &voice.call {
                            let old = &voice.coordinator.prefs;
                            if (&old.input_device, &old.output_device) != (&prefs.input_device, &prefs.output_device) {
                                call.set_devices(prefs.input_device.clone(), prefs.output_device.clone());
                            }
                            call.set_output_volume(prefs.output_volume);
                            call.set_threshold_db(prefs.threshold_db);
                        }
                        voice.coordinator.prefs = prefs;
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

    Ok((Backend { commands }, event_rx))
}

/// The open voice connection and what decides about it.
struct VoiceRunner {
    coordinator: Coordinator,
    call: Option<VoiceHandle>,
    /// Counts connections, to tell a current event from a stale one.
    generation: u64,
    events: UnboundedSender<(u64, VoiceEvent)>,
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
        self.call = Some(rustcord_voice::connect(params, events));
    }

    fn hangup(&mut self) {
        // Whatever the old connection still reports no longer matters.
        self.generation += 1;
        self.call = None;
    }
}

struct Context {
    rest: Client,
    events: UnboundedSender<BackendEvent>,
    image_slots: Semaphore,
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
        } => {
            let error = match read_uploads(attachments).await {
                Ok(attachments) => {
                    let message = CreateMessage {
                        content,
                        nonce: Some(nonce.clone()),
                        reply_to,
                        attachments,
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
        Command::Ack { channel, message } => {
            // Best effort: a failed read receipt is not worth surfacing.
            let _ = rest.ack_message(channel, message).await;
            None
        }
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
        Command::Search {
            guild,
            channel,
            query,
        } => Some(BackendEvent::SearchResults {
            result: rest
                .search(guild, channel, &query, 0)
                .await
                .map_err(describe),
            query,
        }),
        Command::OpenDm(user) => Some(BackendEvent::DmOpened(
            rest.create_dm(user).await.map(Box::new).map_err(describe),
        )),
        Command::SetMuted {
            guild,
            channel,
            muted,
        } => failed(rest.set_muted(guild, channel, muted).await),
        Command::LeaveGuild(guild) => failed(rest.leave_guild(guild).await),
        Command::SetFriend { user, friend } => failed(rest.set_relationship(user, friend).await),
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
        | Command::JoinVoice(_)
        | Command::LeaveVoice
        | Command::VoiceWaitOver
        | Command::VoiceFlags { .. }
        | Command::VoicePrefs(_) => None,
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
            .map_err(|error| format!("Could not read {filename}: {error}"))?
            .len();
        if size > MAX_UPLOAD {
            return Err(format!("{filename} is larger than 25 MB."));
        }
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|error| format!("Could not read {filename}: {error}"))?;
        uploads.push(Upload { filename, bytes });
    }
    Ok(uploads)
}

/// An error message fit to show to the user.
pub fn describe(error: RestError) -> String {
    match error {
        RestError::Unauthorized => "Your login was rejected. Log in again.".into(),
        RestError::Forbidden => "You do not have permission to do that.".into(),
        RestError::NotFound => "That no longer exists.".into(),
        RestError::CaptchaRequired => {
            "A captcha is required. Complete this action in the official client.".into()
        }
        RestError::RateLimited { retry_after } => {
            format!(
                "Rate limited. Try again in {} seconds.",
                retry_after.as_secs().max(1)
            )
        }
        other => other.to_string(),
    }
}
