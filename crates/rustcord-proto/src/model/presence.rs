use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::Id;
use crate::model::lenient::{lenient_option, lenient_vec, null_default};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub enum Status {
    Online,
    Idle,
    Dnd,
    #[default]
    Offline,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Idle => "idle",
            Self::Dnd => "dnd",
            Self::Offline => "invisible",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "online" => Self::Online,
            "idle" => Self::Idle,
            "dnd" => Self::Dnd,
            _ => Self::Offline,
        }
    }
}

impl<'de> Deserialize<'de> for Status {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::String(text) => Self::parse(&text),
            _ => Self::Offline,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Presence {
    pub user_id: Id,
    pub guild_id: Option<Id>,
    pub status: Status,
    pub activities: Vec<Activity>,
}

impl<'de> Deserialize<'de> for Presence {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct UserRef {
            id: Id,
        }
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default, deserialize_with = "lenient_option")]
            user: Option<UserRef>,
            #[serde(default, deserialize_with = "lenient_option")]
            user_id: Option<Id>,
            #[serde(default, deserialize_with = "lenient_option")]
            guild_id: Option<Id>,
            #[serde(default)]
            status: Status,
            #[serde(default, deserialize_with = "lenient_vec")]
            activities: Vec<Activity>,
        }
        let raw = Raw::deserialize(deserializer)?;
        let user_id = raw
            .user_id
            .or(raw.user.map(|user| user.id))
            .ok_or_else(|| serde::de::Error::custom("presence without a user"))?;
        Ok(Presence {
            user_id,
            guild_id: raw.guild_id,
            status: raw.status,
            activities: raw.activities,
        })
    }
}

/// Something a user is doing: a game, a stream, a custom status.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Activity {
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    /// 0 playing, 1 streaming, 2 listening, 3 watching, 4 custom, 5 competing.
    #[serde(rename = "type", default, deserialize_with = "null_default")]
    pub kind: u8,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub details: Option<String>,
}

impl Activity {
    /// One line describing the activity, as shown under a user's name.
    pub fn summary(&self) -> String {
        match self.kind {
            0 => format!("Playing {}", self.name),
            1 => format!(
                "Streaming {}",
                self.details.as_deref().unwrap_or(&self.name)
            ),
            2 => format!("Listening to {}", self.name),
            3 => format!("Watching {}", self.name),
            4 => self.state.clone().unwrap_or_default(),
            5 => format!("Competing in {}", self.name),
            _ => self.name.clone(),
        }
    }
}

/// A user's connection to a voice channel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct VoiceState {
    #[serde(default, deserialize_with = "lenient_option")]
    pub guild_id: Option<Id>,
    /// `None` when the user left voice.
    #[serde(default, deserialize_with = "lenient_option")]
    pub channel_id: Option<Id>,
    pub user_id: Id,
    #[serde(default, deserialize_with = "null_default")]
    pub session_id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub mute: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub deaf: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub self_mute: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub self_deaf: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub self_video: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub self_stream: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub suppress: bool,
}

/// A friendship, block or pending friend request.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Relationship {
    /// The other user's id.
    pub id: Id,
    /// 1 friend, 2 blocked, 3 incoming request, 4 outgoing request.
    #[serde(rename = "type", default, deserialize_with = "null_default")]
    pub kind: u8,
    #[serde(default, deserialize_with = "lenient_option")]
    pub user: Option<crate::model::User>,
    #[serde(default)]
    pub nickname: Option<String>,
}

/// Notification settings of one server (or of DMs when `guild_id` is none).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UserGuildSettings {
    #[serde(default, deserialize_with = "lenient_option")]
    pub guild_id: Option<Id>,
    #[serde(default, deserialize_with = "null_default")]
    pub muted: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub suppress_everyone: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub suppress_roles: bool,
    /// 0 all messages, 1 only mentions, 2 nothing, 3 inherit.
    #[serde(default, deserialize_with = "null_default")]
    pub message_notifications: u8,
    #[serde(default, deserialize_with = "channel_overrides")]
    pub channel_overrides: Vec<ChannelOverride>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelOverride {
    pub channel_id: Id,
    #[serde(default, deserialize_with = "null_default")]
    pub muted: bool,
    #[serde(default = "inherit", deserialize_with = "null_inherit")]
    pub message_notifications: u8,
    #[serde(default, deserialize_with = "null_default")]
    pub collapsed: bool,
}

fn inherit() -> u8 {
    3
}

fn null_inherit<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    Ok(Option::<u8>::deserialize(deserializer)?.unwrap_or(3))
}

/// Overrides arrive either as an array or as a map keyed by channel id.
fn channel_overrides<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ChannelOverride>, D::Error> {
    let items = match Value::deserialize(deserializer)? {
        Value::Array(items) => items,
        Value::Object(map) => map.into_iter().map(|(_, value)| value).collect(),
        _ => Vec::new(),
    };
    Ok(items
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}
