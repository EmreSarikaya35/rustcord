use std::fmt;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::client::ClientProperties;
use crate::gateway::Opcode;
use crate::model::Status;
use crate::{Id, ProtoError};

/// A frame received from the gateway.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Incoming {
    pub op: Opcode,
    #[serde(default)]
    pub d: Value,
    #[serde(default)]
    pub s: Option<u64>,
    #[serde(default)]
    pub t: Option<String>,
}

impl Incoming {
    pub fn parse(text: &str) -> Result<Self, ProtoError> {
        let value: Value = serde_json::from_str(text)?;
        if !value.is_object() {
            return Err(ProtoError::FrameNotAnObject);
        }
        Ok(serde_json::from_value(value)?)
    }

    /// The heartbeat interval carried by a `Hello` frame.
    pub fn heartbeat_interval_ms(&self) -> Option<u64> {
        self.d.get("heartbeat_interval")?.as_u64()
    }
}

/// The handshake that starts a session.
#[derive(Clone, PartialEq, Eq)]
pub struct Identify {
    pub token: String,
    pub properties: ClientProperties,
    pub capabilities: u32,
    /// The status to start with. Discord restores the last known status of
    /// the account when this is `None`.
    pub status: Option<Status>,
}

impl Identify {
    pub fn new(token: impl Into<String>, properties: ClientProperties) -> Self {
        Self {
            token: token.into(),
            properties,
            capabilities: crate::client::CAPABILITIES,
            status: None,
        }
    }

    fn to_value(&self) -> Value {
        json!({
            "token": self.token,
            "capabilities": self.capabilities,
            "properties": self.properties,
            "presence": {
                "status": self.status.map_or("unknown", Status::as_str),
                "since": 0,
                "activities": [],
                "afk": false,
            },
            "compress": false,
            "client_state": {"guild_versions": {}},
        })
    }
}

impl fmt::Debug for Identify {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identify")
            .field("token", &"<redacted>")
            .field("capabilities", &self.capabilities)
            .finish_non_exhaustive()
    }
}

/// Which live data of a server the gateway should send.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuildSubscription {
    pub typing: bool,
    pub activities: bool,
    pub threads: bool,
    /// Member list ranges to keep in sync, per channel.
    pub channels: Vec<(Id, Vec<(u32, u32)>)>,
}

/// A frame sent to the gateway.
// Frames are built once and serialized right away; their size is irrelevant.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq, Eq)]
pub enum Outgoing {
    Heartbeat(Option<u64>),
    Identify(Identify),
    Resume {
        token: String,
        session_id: String,
        seq: u64,
    },
    /// Subscribes to live events of servers. Large servers send messages,
    /// typing and member updates only to subscribed sessions.
    GuildSubscriptions(Vec<(Id, GuildSubscription)>),
    RequestGuildMembers {
        guild_id: Id,
        user_ids: Vec<Id>,
        presences: bool,
    },
    UpdatePresence {
        status: Status,
        afk: bool,
        /// The custom status: its text and its emoji.
        custom: Option<(String, Option<String>)>,
        /// The song being played on this computer, shown as "Listening to".
        listening: Option<Listening>,
    },
    /// Joins, moves between or (with no channel) leaves voice channels.
    UpdateVoiceState {
        guild_id: Option<Id>,
        channel_id: Option<Id>,
        self_mute: bool,
        self_deaf: bool,
        self_video: bool,
    },
    /// Asks for the ongoing call of a private channel.
    RequestCallConnect {
        channel_id: Id,
    },
    /// Starts sharing the screen in the voice channel the client is in.
    StreamCreate {
        guild_id: Option<Id>,
        channel_id: Id,
    },
    /// Starts watching someone's shared screen.
    StreamWatch {
        stream_key: String,
    },
    /// Stops watching a shared screen, or ends the client's own.
    StreamDelete {
        stream_key: String,
    },
    StreamSetPaused {
        stream_key: String,
        paused: bool,
    },
}

/// A song shown as "Listening to {name}": the title, its artist and, when
/// known, when it started and ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listening {
    /// What plays it, such as "Apple Music".
    pub name: String,
    pub title: String,
    pub artist: Option<String>,
    /// Milliseconds since 1970.
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
}

impl Listening {
    fn to_value(&self) -> serde_json::Value {
        let mut activity = json!({
            "name": self.name,
            "type": 2,
            "details": clip(&self.title),
        });
        if let Some(artist) = self.artist.as_deref().filter(|a| !a.is_empty()) {
            activity["state"] = json!(clip(artist));
        }
        if let Some(start) = self.start_ms {
            let mut times = json!({"start": start});
            if let Some(end) = self.end_ms.filter(|end| *end > start) {
                times["end"] = json!(end);
            }
            activity["timestamps"] = times;
        }
        activity
    }
}

/// Discord takes at most 128 characters in these fields.
fn clip(text: &str) -> String {
    text.chars().take(128).collect()
}

impl Outgoing {
    pub fn to_json(&self) -> String {
        let (op, d) = match self {
            Self::Heartbeat(seq) => (1, json!(seq)),
            Self::Identify(identify) => (2, identify.to_value()),
            Self::Resume {
                token,
                session_id,
                seq,
            } => (
                6,
                json!({"token": token, "session_id": session_id, "seq": seq}),
            ),
            Self::GuildSubscriptions(guilds) => {
                let mut subscriptions = serde_json::Map::new();
                for (guild, sub) in guilds {
                    let mut channels = serde_json::Map::new();
                    for (channel, ranges) in &sub.channels {
                        let ranges: Vec<[u32; 2]> = ranges.iter().map(|r| [r.0, r.1]).collect();
                        channels.insert(channel.to_string(), json!(ranges));
                    }
                    subscriptions.insert(
                        guild.to_string(),
                        json!({
                            "typing": sub.typing,
                            "activities": sub.activities,
                            "threads": sub.threads,
                            "channels": channels,
                        }),
                    );
                }
                (37, json!({"subscriptions": subscriptions}))
            }
            Self::RequestGuildMembers {
                guild_id,
                user_ids,
                presences,
            } => (
                8,
                json!({"guild_id": [guild_id], "user_ids": user_ids, "presences": presences}),
            ),
            Self::UpdatePresence {
                status,
                afk,
                custom,
                listening,
            } => {
                let mut activities: Vec<_> = custom
                    .iter()
                    .map(|(text, emoji)| {
                        let mut activity =
                            json!({"name": "Custom Status", "type": 4, "state": text});
                        if let Some(emoji) = emoji {
                            activity["emoji"] =
                                json!({"id": null, "name": emoji, "animated": false});
                        }
                        activity
                    })
                    .collect();
                if let Some(listening) = listening {
                    activities.push(listening.to_value());
                }
                (
                    3,
                    json!({"status": status.as_str(), "since": 0, "activities": activities, "afk": afk}),
                )
            }
            Self::UpdateVoiceState {
                guild_id,
                channel_id,
                self_mute,
                self_deaf,
                self_video,
            } => (
                4,
                json!({
                    "guild_id": guild_id,
                    "channel_id": channel_id,
                    "self_mute": self_mute,
                    "self_deaf": self_deaf,
                    "self_video": self_video,
                    "flags": 2,
                }),
            ),
            Self::RequestCallConnect { channel_id } => (13, json!({"channel_id": channel_id})),
            Self::StreamCreate {
                guild_id,
                channel_id,
            } => (
                18,
                match guild_id {
                    Some(guild_id) => json!({
                        "type": "guild",
                        "guild_id": guild_id,
                        "channel_id": channel_id,
                        "preferred_region": null,
                    }),
                    None => json!({
                        "type": "call",
                        "channel_id": channel_id,
                        "preferred_region": null,
                    }),
                },
            ),
            Self::StreamWatch { stream_key } => (20, json!({"stream_key": stream_key})),
            Self::StreamDelete { stream_key } => (19, json!({"stream_key": stream_key})),
            Self::StreamSetPaused { stream_key, paused } => {
                (22, json!({"stream_key": stream_key, "paused": paused}))
            }
        };
        // Built by hand so that `op` always comes first, which keeps frames
        // easy to read in logs and stable in tests.
        format!(r#"{{"op":{op},"d":{d}}}"#)
    }
}

impl fmt::Debug for Outgoing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Heartbeat(seq) => f.debug_tuple("Heartbeat").field(seq).finish(),
            Self::Identify(identify) => f.debug_tuple("Identify").field(identify).finish(),
            Self::Resume {
                session_id, seq, ..
            } => f
                .debug_struct("Resume")
                .field("token", &"<redacted>")
                .field("session_id", session_id)
                .field("seq", seq)
                .finish(),
            // None of the remaining frames carries a secret.
            other => f.write_str(&other.to_json()),
        }
    }
}
