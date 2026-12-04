use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::Id;
use crate::model::lenient::{lenient_option, lenient_vec};
use crate::model::{Attachment, Channel, Embed, Guild, Message, User};

/// A dispatch event, decoded as far as this client understands it.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Ready(Box<Ready>),
    Resumed,
    MessageCreate(Box<Message>),
    MessageUpdate(Box<MessageUpdate>),
    MessageDelete {
        id: Id,
        channel_id: Id,
    },
    MessageAck {
        channel_id: Id,
        message_id: Id,
    },
    ChannelCreate(Channel),
    ChannelUpdate(Channel),
    ChannelDelete(Channel),
    GuildCreate(Box<Guild>),
    /// `unavailable` is true for an outage and false when the user left or
    /// was removed.
    GuildDelete {
        id: Id,
        unavailable: bool,
    },
    /// An event this client does not handle, or a known event whose body did
    /// not parse.
    Unknown {
        name: String,
    },
}

impl Event {
    /// Decodes a dispatch. Never fails: anything unrecognized or malformed
    /// becomes [`Event::Unknown`].
    pub fn from_dispatch(name: &str, d: Value) -> Event {
        Self::decode(name, d).unwrap_or_else(|| Event::Unknown {
            name: name.to_owned(),
        })
    }

    fn decode(name: &str, d: Value) -> Option<Event> {
        fn parse<T: serde::de::DeserializeOwned>(d: Value) -> Option<T> {
            serde_json::from_value(d).ok()
        }

        #[derive(Deserialize)]
        struct Delete {
            id: Id,
            channel_id: Id,
        }
        #[derive(Deserialize)]
        struct Ack {
            channel_id: Id,
            message_id: Id,
        }
        #[derive(Deserialize)]
        struct GuildDelete {
            id: Id,
            #[serde(default)]
            unavailable: Option<bool>,
        }

        Some(match name {
            "READY" => Event::Ready(parse(d)?),
            "RESUMED" => Event::Resumed,
            "MESSAGE_CREATE" => Event::MessageCreate(parse(d)?),
            "MESSAGE_UPDATE" => Event::MessageUpdate(parse(d)?),
            "MESSAGE_DELETE" => {
                let Delete { id, channel_id } = parse(d)?;
                Event::MessageDelete { id, channel_id }
            }
            "MESSAGE_ACK" => {
                let Ack {
                    channel_id,
                    message_id,
                } = parse(d)?;
                Event::MessageAck {
                    channel_id,
                    message_id,
                }
            }
            "CHANNEL_CREATE" => Event::ChannelCreate(parse(d)?),
            "CHANNEL_UPDATE" => Event::ChannelUpdate(parse(d)?),
            "CHANNEL_DELETE" => Event::ChannelDelete(parse(d)?),
            "GUILD_CREATE" => Event::GuildCreate(parse(d)?),
            "GUILD_DELETE" => {
                let GuildDelete { id, unavailable } = parse(d)?;
                Event::GuildDelete {
                    id,
                    unavailable: unavailable.unwrap_or(false),
                }
            }
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Ready {
    pub session_id: String,
    #[serde(default)]
    pub resume_gateway_url: Option<String>,
    pub user: User,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub guilds: Vec<Guild>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub private_channels: Vec<Channel>,
    #[serde(default, deserialize_with = "read_states")]
    pub read_state: Vec<ReadState>,
}

/// How far the user has read in one channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadState {
    pub channel_id: Id,
    /// `None` when the channel has never been read.
    pub last_message_id: Option<Id>,
    pub mention_count: u32,
}

/// Accepts both the bare array and the versioned `{"entries": [...]}` form,
/// and keeps only channel read states.
fn read_states<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<ReadState>, D::Error> {
    #[derive(Deserialize)]
    struct Raw {
        id: Id,
        #[serde(default)]
        read_state_type: Option<u8>,
        #[serde(default, deserialize_with = "lenient_option")]
        last_message_id: Option<Id>,
        #[serde(default)]
        mention_count: Option<u32>,
    }

    let entries = match Value::deserialize(deserializer)? {
        Value::Array(items) => items,
        Value::Object(mut map) => match map.remove("entries") {
            Some(Value::Array(items)) => items,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };

    Ok(entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value::<Raw>(entry).ok())
        .filter(|raw| raw.read_state_type.unwrap_or(0) == 0)
        .map(|raw| ReadState {
            channel_id: raw.id,
            last_message_id: raw.last_message_id.filter(|id| id.0 != 0),
            mention_count: raw.mention_count.unwrap_or(0),
        })
        .collect())
}

/// A partial message update. Only `id` and `channel_id` are guaranteed; every
/// other field is present only when it changed.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct MessageUpdate {
    pub id: Id,
    pub channel_id: Id,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub edited_timestamp: Option<String>,
    #[serde(default, deserialize_with = "optional_lenient_vec")]
    pub mentions: Option<Vec<User>>,
    #[serde(default)]
    pub mention_everyone: Option<bool>,
    #[serde(default, deserialize_with = "optional_lenient_vec")]
    pub attachments: Option<Vec<Attachment>>,
    #[serde(default, deserialize_with = "optional_lenient_vec")]
    pub embeds: Option<Vec<Embed>>,
}

/// Like `lenient_vec`, but distinguishes an absent or null field (`None`)
/// from a present array.
fn optional_lenient_vec<'de, D, T>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(match Value::deserialize(deserializer)? {
        Value::Array(items) => Some(
            items
                .into_iter()
                .filter_map(|item| serde_json::from_value(item).ok())
                .collect(),
        ),
        _ => None,
    })
}
