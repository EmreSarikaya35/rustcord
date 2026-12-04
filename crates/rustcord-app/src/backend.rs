//! The network side of the app, on its own thread.
//!
//! The UI thread never waits on the network. It sends [`Command`]s here and
//! receives [`BackendEvent`]s back.

use std::sync::Arc;
use std::thread;

use rustcord_proto::Id;
use rustcord_proto::gateway::conn::{
    Backoff, DEFAULT_GATEWAY_URL, GatewayConfig, GatewayUpdate, connect,
};
use rustcord_proto::gateway::{Identify, IdentifyProperties};
use rustcord_proto::model::Message;
use rustcord_proto::rest::{Client, CreateMessage, DEFAULT_BASE_URL, RestError};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Messages fetched when a channel is opened or scrolled back.
pub const PAGE_SIZE: u8 = 50;

#[derive(Debug)]
pub enum Command {
    /// Fetch the newest page of a channel.
    OpenChannel(Id),
    /// Fetch the page before the given message.
    LoadOlder {
        channel: Id,
        before: Id,
    },
    Send {
        channel: Id,
        content: String,
    },
    Ack {
        channel: Id,
        message: Id,
    },
}

#[derive(Debug)]
pub enum BackendEvent {
    Gateway(GatewayUpdate),
    Latest {
        channel: Id,
        result: Result<Vec<Message>, String>,
    },
    Older {
        channel: Id,
        result: Result<Vec<Message>, String>,
    },
    SendFailed {
        channel: Id,
        error: String,
    },
}

/// Handle to the network thread. Dropping it disconnects.
pub struct Backend {
    commands: UnboundedSender<Command>,
}

impl Backend {
    pub fn send(&self, command: Command) {
        // The thread only stops when this handle is dropped.
        let _ = self.commands.send(command);
    }
}

pub fn start(token: String) -> Result<(Backend, UnboundedReceiver<BackendEvent>), String> {
    let rest = Client::new(&token, DEFAULT_BASE_URL).map_err(|error| error.to_string())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("rustcord-net")
        .build()
        .map_err(|error| error.to_string())?;

    let (commands, mut command_rx) = unbounded_channel::<Command>();
    let (events, event_rx) = unbounded_channel::<BackendEvent>();
    let config = GatewayConfig {
        url: DEFAULT_GATEWAY_URL.to_owned(),
        identify: Identify {
            token,
            properties: IdentifyProperties {
                os: std::env::consts::OS.to_owned(),
                browser: "rustcord".to_owned(),
                device: String::new(),
            },
            capabilities: None,
            compress: false,
        },
        backoff: Backoff::default(),
    };

    thread::Builder::new()
        .name("rustcord-backend".into())
        .spawn(move || {
            runtime.block_on(async move {
                let rest = Arc::new(rest);
                let (mut gateway, _handle) = connect(config);
                loop {
                    tokio::select! {
                        update = gateway.recv() => match update {
                            Some(update) => {
                                if events.send(BackendEvent::Gateway(update)).is_err() {
                                    break;
                                }
                            }
                            // The gateway stopped for good; keep serving HTTP
                            // until the UI lets go.
                            None => match command_rx.recv().await {
                                Some(command) => run(command, &rest, &events),
                                None => break,
                            },
                        },
                        command = command_rx.recv() => match command {
                            Some(command) => run(command, &rest, &events),
                            None => break,
                        },
                    }
                }
            });
        })
        .map_err(|error| error.to_string())?;

    Ok((Backend { commands }, event_rx))
}

fn run(command: Command, rest: &Arc<Client>, events: &UnboundedSender<BackendEvent>) {
    let rest = rest.clone();
    let events = events.clone();
    tokio::spawn(async move {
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
            Command::Send { channel, content } => {
                let message = CreateMessage {
                    content,
                    nonce: None,
                    reply_to: None,
                };
                match rest.send_message(channel, &message).await {
                    // The message itself arrives over the gateway.
                    Ok(_) => None,
                    Err(error) => Some(BackendEvent::SendFailed {
                        channel,
                        error: describe(error),
                    }),
                }
            }
            Command::Ack { channel, message } => {
                // Best effort: a failed read receipt is not worth surfacing.
                let _ = rest.ack_message(channel, message).await;
                None
            }
        };
        if let Some(event) = event {
            let _ = events.send(event);
        }
    });
}

/// An error message fit to show to the user.
fn describe(error: RestError) -> String {
    match error {
        RestError::Unauthorized => "Your token was rejected. Log in again.".into(),
        RestError::Forbidden => "You do not have access to this channel.".into(),
        RestError::NotFound => "This channel or message no longer exists.".into(),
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
