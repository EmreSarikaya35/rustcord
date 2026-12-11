use serde::{Deserialize, Deserializer};
use serde_json::Value;

use std::collections::HashMap;

use crate::Id;
use crate::folders::GuildFolders;
use crate::model::lenient::{lenient_option, lenient_vec, null_default};
use crate::model::{
    Attachment, Channel, Embed, Emoji, Guild, Member, Message, Presence, Reaction, Relationship,
    Role, Status, User, UserGuildSettings, VoiceState,
};

/// A dispatch event, decoded as far as this client understands it.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Ready(Box<Ready>),
    ReadySupplemental(Box<ReadySupplemental>),
    Resumed,
    MessageCreate(Box<Message>),
    MessageUpdate(Box<MessageUpdate>),
    MessageDelete {
        id: Id,
        channel_id: Id,
    },
    MessageDeleteBulk {
        ids: Vec<Id>,
        channel_id: Id,
    },
    MessageAck {
        channel_id: Id,
        message_id: Id,
        /// `None` keeps the current count.
        mention_count: Option<u32>,
    },
    /// The account's settings changed, here or on another device.
    SettingsProto {
        folders: Option<GuildFolders>,
        status: Option<crate::status::StatusSettings>,
    },
    ReactionAdd(ReactionEvent),
    /// Someone voted in a poll (`true`) or took a vote back.
    PollVote(PollVoteEvent, bool),
    ReactionRemove(ReactionEvent),
    ReactionAddMany {
        channel_id: Id,
        message_id: Id,
        reactions: Vec<(Emoji, Vec<Id>)>,
    },
    ReactionRemoveAll {
        channel_id: Id,
        message_id: Id,
    },
    ReactionRemoveEmoji {
        channel_id: Id,
        message_id: Id,
        emoji: Emoji,
    },
    TypingStart {
        channel_id: Id,
        user_id: Id,
        member: Option<Box<Member>>,
    },
    PresenceUpdate(Box<Presence>),
    ChannelCreate(Channel),
    ChannelUpdate(Channel),
    ChannelDelete(Channel),
    ThreadCreate(Channel),
    ThreadUpdate(Channel),
    ThreadDelete {
        id: Id,
    },
    /// New last-message ids, and for unsubscribed servers voice changes, sent
    /// in place of individual message events.
    PassiveUpdate(Box<PassiveUpdate>),
    ChannelRecipientAdd {
        channel_id: Id,
        user: User,
    },
    ChannelRecipientRemove {
        channel_id: Id,
        user: User,
    },
    GuildCreate(Box<Guild>),
    GuildUpdate(Box<Guild>),
    /// `unavailable` is true for an outage and false when the user left or
    /// was removed.
    GuildDelete {
        id: Id,
        unavailable: bool,
    },
    GuildRoleUpsert {
        guild_id: Id,
        role: Role,
    },
    GuildRoleDelete {
        guild_id: Id,
        role_id: Id,
    },
    GuildEmojisUpdate {
        guild_id: Id,
        emojis: Vec<Emoji>,
    },
    GuildStickersUpdate {
        guild_id: Id,
        stickers: Vec<crate::model::Sticker>,
    },
    GuildMemberUpdate {
        guild_id: Id,
        member: Box<Member>,
    },
    GuildMembersChunk {
        guild_id: Id,
        members: Vec<Member>,
        presences: Vec<Presence>,
    },
    GuildMemberListUpdate(Box<MemberListUpdate>),
    VoiceStateUpdate {
        state: Box<VoiceState>,
        member: Option<Box<Member>>,
    },
    VoiceServerUpdate(VoiceServer),
    /// A shared screen can be connected to: the client's own, or one it
    /// asked to watch.
    StreamCreate {
        stream_key: String,
        /// Stands in for the server id on the stream's own connection.
        rtc_server_id: Id,
        paused: bool,
    },
    StreamServerUpdate(StreamServer),
    /// A shared screen ended or could not be watched.
    StreamDelete {
        stream_key: String,
        reason: String,
    },
    CallCreate(Box<Call>),
    CallUpdate(Box<Call>),
    CallDelete {
        channel_id: Id,
    },
    UserUpdate(Box<User>),
    RelationshipAdd(Box<Relationship>),
    RelationshipRemove {
        id: Id,
    },
    UserGuildSettingsUpdate(Box<UserGuildSettings>),
    /// The order of the server bar or its folders changed, here or on
    /// another device.
    GuildFoldersUpdate(GuildFolders),
    /// The account's own status changed, possibly from another device.
    SessionsReplace(Status),
    /// An event this client does not handle.
    Unknown {
        name: String,
    },
    /// A known event whose body did not parse, with the reason. Seeing one
    /// means Discord changed something this client relies on.
    Malformed {
        name: String,
        error: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ReactionEvent {
    pub user_id: Id,
    pub channel_id: Id,
    pub message_id: Id,
    pub emoji: Emoji,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PollVoteEvent {
    pub user_id: Id,
    pub channel_id: Id,
    pub message_id: Id,
    pub answer_id: u32,
}

/// Names one person's shared screen in one voice channel or private call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StreamKey {
    pub guild_id: Option<Id>,
    pub channel_id: Id,
    pub user_id: Id,
}

impl StreamKey {
    /// `guild:<server>:<channel>:<user>` or `call:<channel>:<user>`.
    pub fn parse(key: &str) -> Option<Self> {
        let mut parts = key.split(':');
        let kind = parts.next()?;
        let mut number = || parts.next()?.parse().ok().map(Id);
        let key = match kind {
            "guild" => Self {
                guild_id: Some(number()?),
                channel_id: number()?,
                user_id: number()?,
            },
            "call" => Self {
                guild_id: None,
                channel_id: number()?,
                user_id: number()?,
            },
            _ => return None,
        };
        parts.next().is_none().then_some(key)
    }
}

impl std::fmt::Display for StreamKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.guild_id {
            Some(guild) => write!(f, "guild:{guild}:{}:{}", self.channel_id, self.user_id),
            None => write!(f, "call:{}:{}", self.channel_id, self.user_id),
        }
    }
}

/// Connection details for the server of a shared screen.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct StreamServer {
    pub stream_key: String,
    pub token: String,
    #[serde(default)]
    pub endpoint: Option<String>,
}

impl std::fmt::Debug for StreamServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamServer")
            .field("stream_key", &self.stream_key)
            .field("token", &"<redacted>")
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

/// Connection details for a voice server, sent after joining a channel.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct VoiceServer {
    #[serde(default, deserialize_with = "lenient_option")]
    pub guild_id: Option<Id>,
    #[serde(default, deserialize_with = "lenient_option")]
    pub channel_id: Option<Id>,
    pub token: String,
    /// `None` while Discord is still allocating a server.
    #[serde(default)]
    pub endpoint: Option<String>,
}

impl std::fmt::Debug for VoiceServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceServer")
            .field("guild_id", &self.guild_id)
            .field("channel_id", &self.channel_id)
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

/// A call in a DM or group DM.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Call {
    pub channel_id: Id,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub ringing: Vec<Id>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub voice_states: Vec<VoiceState>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ChannelUnread {
    pub id: Id,
    #[serde(default, deserialize_with = "lenient_option")]
    pub last_message_id: Option<Id>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PassiveUpdate {
    pub guild_id: Id,
    pub channels: Vec<ChannelUnread>,
    pub voice_states: Vec<VoiceState>,
    /// Users who left voice.
    pub removed_voice_states: Vec<Id>,
    pub members: Vec<Member>,
}

/// A change to the member sidebar of a server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemberListUpdate {
    pub guild_id: Id,
    /// Identifies which list this is; channels with the same visibility
    /// share one list.
    pub list_id: String,
    pub ops: Vec<MemberListOp>,
    pub groups: Vec<MemberListGroup>,
    pub member_count: u32,
    pub online_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemberListOp {
    Sync {
        start: usize,
        items: Vec<MemberListItem>,
    },
    Insert {
        index: usize,
        item: MemberListItem,
    },
    Update {
        index: usize,
        item: MemberListItem,
    },
    Delete {
        index: usize,
    },
    Invalidate {
        start: usize,
        end: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemberListItem {
    /// A heading: a hoisted role id, `online` or `offline`.
    Group(MemberListGroup),
    Member {
        member: Box<Member>,
        presence: Option<Box<Presence>>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct MemberListGroup {
    pub id: String,
    #[serde(default)]
    pub count: u32,
}

fn member_list_item(value: Value) -> Option<MemberListItem> {
    let Value::Object(mut map) = value else {
        return None;
    };
    if let Some(group) = map.remove("group") {
        return serde_json::from_value(group)
            .ok()
            .map(MemberListItem::Group);
    }
    let mut raw = map.remove("member")?;
    let presence = raw
        .get_mut("presence")
        .map(Value::take)
        .and_then(|p| serde_json::from_value(p).ok());
    Some(MemberListItem::Member {
        member: serde_json::from_value(raw).ok()?,
        presence,
    })
}

fn member_list_update(mut d: Value) -> Option<MemberListUpdate> {
    fn index(op: &Value) -> Option<usize> {
        Some(op.get("index")?.as_u64()? as usize)
    }
    fn range(op: &Value) -> Option<(usize, usize)> {
        let range = op.get("range")?.as_array()?;
        Some((
            range.first()?.as_u64()? as usize,
            range.get(1)?.as_u64()? as usize,
        ))
    }

    let mut ops = Vec::new();
    for mut op in d.get_mut("ops").map(Value::take)?.as_array_mut()?.drain(..) {
        let kind = op
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let parsed = match kind.as_str() {
            "SYNC" => {
                let (start, _) = range(&op)?;
                let items = match op.get_mut("items").map(Value::take) {
                    Some(Value::Array(items)) => {
                        items.into_iter().filter_map(member_list_item).collect()
                    }
                    _ => Vec::new(),
                };
                MemberListOp::Sync { start, items }
            }
            "INSERT" | "UPDATE" => {
                let index = index(&op)?;
                let Some(item) = op
                    .get_mut("item")
                    .map(Value::take)
                    .and_then(member_list_item)
                else {
                    continue;
                };
                if kind == "INSERT" {
                    MemberListOp::Insert { index, item }
                } else {
                    MemberListOp::Update { index, item }
                }
            }
            "DELETE" => MemberListOp::Delete { index: index(&op)? },
            "INVALIDATE" => {
                let (start, end) = range(&op)?;
                MemberListOp::Invalidate { start, end }
            }
            _ => continue,
        };
        ops.push(parsed);
    }

    #[derive(Deserialize)]
    struct Head {
        guild_id: Id,
        #[serde(default)]
        id: Value,
        #[serde(default, deserialize_with = "lenient_vec")]
        groups: Vec<MemberListGroup>,
        #[serde(default)]
        member_count: u32,
        #[serde(default)]
        online_count: u32,
    }
    let head: Head = serde_json::from_value(d).ok()?;
    Some(MemberListUpdate {
        guild_id: head.guild_id,
        list_id: match head.id {
            Value::String(text) => text,
            other => other.to_string(),
        },
        ops,
        groups: head.groups,
        member_count: head.member_count,
        online_count: head.online_count,
    })
}

thread_local! {
    /// Why the dispatch being decoded on this thread did not parse.
    static DECODE_ERROR: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

impl Event {
    /// Decodes a dispatch. Never fails: an unrecognized event becomes
    /// [`Event::Unknown`], a recognized one that does not parse
    /// [`Event::Malformed`].
    pub fn from_dispatch(name: &str, d: Value) -> Event {
        DECODE_ERROR.with(|slot| slot.borrow_mut().take());
        if let Some(event) = Self::decode(name, d) {
            return event;
        }
        match DECODE_ERROR.with(|slot| slot.borrow_mut().take()) {
            Some(error) => Event::Malformed {
                name: name.to_owned(),
                error,
            },
            None => Event::Unknown {
                name: name.to_owned(),
            },
        }
    }

    fn decode(name: &str, mut d: Value) -> Option<Event> {
        /// Removes the offending values a decoder quotes in its message, so
        /// that an error can be logged without leaking what was received.
        /// Field names, which are short identifiers in backticks, stay.
        fn sanitize(reason: &str) -> String {
            let mut clean = String::with_capacity(reason.len());
            let mut rest = reason;
            while let Some(open) = rest.find(['"', '`']) {
                let quote = rest[open..].chars().next().unwrap_or('"');
                clean.push_str(&rest[..open]);
                let inner = &rest[open + 1..];
                let Some(close) = inner.find(quote) else {
                    // An unterminated quote: drop everything after it.
                    rest = "";
                    clean.push('…');
                    break;
                };
                let quoted = &inner[..close];
                let is_name = quote == '`'
                    && quoted.len() <= 40
                    && !quoted.is_empty()
                    && quoted.chars().all(|c| c.is_ascii_lowercase() || c == '_');
                if is_name {
                    clean.push('`');
                    clean.push_str(quoted);
                    clean.push('`');
                } else {
                    clean.push('…');
                }
                rest = &inner[close + 1..];
            }
            clean.push_str(rest);
            clean
        }

        fn fail(reason: String) {
            DECODE_ERROR.with(|slot| *slot.borrow_mut() = Some(reason));
        }
        fn parse<T: serde::de::DeserializeOwned>(d: Value) -> Option<T> {
            serde_json::from_value(d)
                .map_err(|error| fail(sanitize(&error.to_string())))
                .ok()
        }
        fn id(d: &Value, key: &str) -> Option<Id> {
            let found = d
                .get(key)
                .and_then(|value| serde_json::from_value(value.clone()).ok());
            if found.is_none() {
                fail(format!("missing or invalid `{key}`"));
            }
            found
        }
        fn take<T: serde::de::DeserializeOwned>(d: &mut Value, key: &str) -> Option<T> {
            serde_json::from_value(d.get_mut(key)?.take()).ok()
        }
        fn take_vec<T: serde::de::DeserializeOwned>(d: &mut Value, key: &str) -> Vec<T> {
            match d.get_mut(key).map(Value::take) {
                Some(Value::Array(items)) => items
                    .into_iter()
                    .filter_map(|item| serde_json::from_value(item).ok())
                    .collect(),
                _ => Vec::new(),
            }
        }

        Some(match name {
            "READY" => Event::Ready(parse(d)?),
            "READY_SUPPLEMENTAL" => Event::ReadySupplemental(parse(d)?),
            "RESUMED" => Event::Resumed,
            "MESSAGE_CREATE" => Event::MessageCreate(parse(d)?),
            "MESSAGE_UPDATE" => Event::MessageUpdate(parse(d)?),
            "MESSAGE_DELETE" => Event::MessageDelete {
                id: id(&d, "id")?,
                channel_id: id(&d, "channel_id")?,
            },
            "MESSAGE_DELETE_BULK" => Event::MessageDeleteBulk {
                channel_id: id(&d, "channel_id")?,
                ids: take_vec(&mut d, "ids"),
            },
            "MESSAGE_ACK" => Event::MessageAck {
                channel_id: id(&d, "channel_id")?,
                message_id: id(&d, "message_id")?,
                mention_count: d
                    .get("mention_count")
                    .and_then(Value::as_u64)
                    .map(|count| count as u32),
            },
            "MESSAGE_REACTION_ADD" => Event::ReactionAdd(parse(d)?),
            "MESSAGE_POLL_VOTE_ADD" => Event::PollVote(parse(d)?, true),
            "MESSAGE_POLL_VOTE_REMOVE" => Event::PollVote(parse(d)?, false),
            "MESSAGE_REACTION_REMOVE" => Event::ReactionRemove(parse(d)?),
            "MESSAGE_REACTION_ADD_MANY" => {
                #[derive(Deserialize)]
                struct Debounced {
                    #[serde(default, deserialize_with = "lenient_vec")]
                    users: Vec<Id>,
                    emoji: Emoji,
                }
                Event::ReactionAddMany {
                    channel_id: id(&d, "channel_id")?,
                    message_id: id(&d, "message_id")?,
                    reactions: take_vec::<Debounced>(&mut d, "reactions")
                        .into_iter()
                        .map(|reaction| (reaction.emoji, reaction.users))
                        .collect(),
                }
            }
            "MESSAGE_REACTION_REMOVE_ALL" => Event::ReactionRemoveAll {
                channel_id: id(&d, "channel_id")?,
                message_id: id(&d, "message_id")?,
            },
            "MESSAGE_REACTION_REMOVE_EMOJI" => Event::ReactionRemoveEmoji {
                channel_id: id(&d, "channel_id")?,
                message_id: id(&d, "message_id")?,
                emoji: take(&mut d, "emoji")?,
            },
            "TYPING_START" => Event::TypingStart {
                channel_id: id(&d, "channel_id")?,
                user_id: id(&d, "user_id")?,
                member: take(&mut d, "member").map(Box::new),
            },
            "PRESENCE_UPDATE" => Event::PresenceUpdate(parse(d)?),
            "CHANNEL_CREATE" => Event::ChannelCreate(parse(d)?),
            "CHANNEL_UPDATE" => Event::ChannelUpdate(parse(d)?),
            "CHANNEL_DELETE" => Event::ChannelDelete(parse(d)?),
            "THREAD_CREATE" => Event::ThreadCreate(parse(d)?),
            "THREAD_UPDATE" => Event::ThreadUpdate(parse(d)?),
            "THREAD_DELETE" => Event::ThreadDelete { id: id(&d, "id")? },
            "CHANNEL_UNREAD_UPDATE" => Event::PassiveUpdate(Box::new(PassiveUpdate {
                guild_id: id(&d, "guild_id")?,
                channels: take_vec(&mut d, "channel_unread_updates"),
                ..PassiveUpdate::default()
            })),
            "PASSIVE_UPDATE_V1" => Event::PassiveUpdate(Box::new(PassiveUpdate {
                guild_id: id(&d, "guild_id")?,
                channels: take_vec(&mut d, "channels"),
                voice_states: take_vec(&mut d, "voice_states"),
                removed_voice_states: Vec::new(),
                members: take_vec(&mut d, "members"),
            })),
            "PASSIVE_UPDATE_V2" => Event::PassiveUpdate(Box::new(PassiveUpdate {
                guild_id: id(&d, "guild_id")?,
                channels: take_vec(&mut d, "updated_channels"),
                voice_states: take_vec(&mut d, "updated_voice_states"),
                removed_voice_states: take_vec(&mut d, "removed_voice_states"),
                members: take_vec(&mut d, "updated_members"),
            })),
            "CHANNEL_RECIPIENT_ADD" => Event::ChannelRecipientAdd {
                channel_id: id(&d, "channel_id")?,
                user: take(&mut d, "user")?,
            },
            "CHANNEL_RECIPIENT_REMOVE" => Event::ChannelRecipientRemove {
                channel_id: id(&d, "channel_id")?,
                user: take(&mut d, "user")?,
            },
            "GUILD_CREATE" => Event::GuildCreate(parse(d)?),
            "GUILD_UPDATE" => Event::GuildUpdate(parse(d)?),
            "GUILD_DELETE" => Event::GuildDelete {
                id: id(&d, "id")?,
                unavailable: d.get("unavailable").and_then(Value::as_bool) == Some(true),
            },
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => Event::GuildRoleUpsert {
                guild_id: id(&d, "guild_id")?,
                role: take(&mut d, "role")?,
            },
            "GUILD_ROLE_DELETE" => Event::GuildRoleDelete {
                guild_id: id(&d, "guild_id")?,
                role_id: id(&d, "role_id")?,
            },
            "GUILD_STICKERS_UPDATE" => Event::GuildStickersUpdate {
                guild_id: id(&d, "guild_id")?,
                stickers: take_vec(&mut d, "stickers"),
            },
            "GUILD_EMOJIS_UPDATE" => Event::GuildEmojisUpdate {
                guild_id: id(&d, "guild_id")?,
                emojis: take_vec(&mut d, "emojis"),
            },
            "GUILD_MEMBER_UPDATE" => Event::GuildMemberUpdate {
                guild_id: id(&d, "guild_id")?,
                member: parse(d)?,
            },
            "GUILD_MEMBERS_CHUNK" => Event::GuildMembersChunk {
                guild_id: id(&d, "guild_id")?,
                members: take_vec(&mut d, "members"),
                presences: take_vec(&mut d, "presences"),
            },
            "GUILD_MEMBER_LIST_UPDATE" => {
                Event::GuildMemberListUpdate(Box::new(member_list_update(d)?))
            }
            "VOICE_STATE_UPDATE" => {
                let member = take(&mut d, "member").map(Box::new);
                Event::VoiceStateUpdate {
                    state: parse(d)?,
                    member,
                }
            }
            "VOICE_SERVER_UPDATE" => Event::VoiceServerUpdate(parse(d)?),
            "STREAM_CREATE" => Event::StreamCreate {
                stream_key: d.get("stream_key")?.as_str()?.to_owned(),
                rtc_server_id: id(&d, "rtc_server_id")?,
                paused: d.get("paused").and_then(Value::as_bool).unwrap_or(false),
            },
            "STREAM_SERVER_UPDATE" => Event::StreamServerUpdate(parse(d)?),
            "STREAM_DELETE" => Event::StreamDelete {
                stream_key: d.get("stream_key")?.as_str()?.to_owned(),
                reason: d
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            },
            "CALL_CREATE" => Event::CallCreate(parse(d)?),
            "CALL_UPDATE" => Event::CallUpdate(parse(d)?),
            "CALL_DELETE" => Event::CallDelete {
                channel_id: id(&d, "channel_id")?,
            },
            "USER_UPDATE" => Event::UserUpdate(parse(d)?),
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => Event::RelationshipAdd(parse(d)?),
            "RELATIONSHIP_REMOVE" => Event::RelationshipRemove { id: id(&d, "id")? },
            "USER_GUILD_SETTINGS_UPDATE" => Event::UserGuildSettingsUpdate(parse(d)?),
            "USER_SETTINGS_PROTO_UPDATE" => {
                // Type 1 is the preloaded settings, where the folders live.
                let settings = d.get("settings")?;
                if settings.get("type").and_then(Value::as_u64) != Some(1) {
                    return None;
                }
                let proto = settings.get("proto")?.as_str()?;
                let folders = GuildFolders::from_settings_proto(proto);
                let status = crate::status::StatusSettings::from_settings_proto(proto);
                if folders.is_none() && status.is_none() {
                    return None;
                }
                Event::SettingsProto { folders, status }
            }
            "USER_SETTINGS_UPDATE" => Event::GuildFoldersUpdate(GuildFolders::from_legacy(&d)?),
            "SESSIONS_REPLACE" => {
                let sessions = d.as_array()?;
                // The `all` pseudo-session, when present, is the merged status.
                let session = sessions
                    .iter()
                    .find(|s| s.get("session_id").and_then(Value::as_str) == Some("all"))
                    .or(sessions.first())?;
                Event::SessionsReplace(Status::parse(session.get("status")?.as_str()?))
            }
            _ => return None,
        })
    }
}

/// Everything needed to start: the account, its servers, DMs and read state.
///
/// Deduplicated payloads (see the `DEDUPE_USER_OBJECTS` capability) are
/// rehydrated while decoding, so consumers always see full objects.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ready {
    pub session_id: String,
    pub resume_gateway_url: Option<String>,
    pub user: User,
    pub guilds: Vec<Guild>,
    pub private_channels: Vec<Channel>,
    pub read_state: Vec<ReadState>,
    pub relationships: Vec<Relationship>,
    pub user_guild_settings: Vec<UserGuildSettings>,
    pub presences: Vec<Presence>,
    /// The order of the server bar and its folders, when the account's
    /// settings came along.
    pub guild_folders: Option<GuildFolders>,
    /// The status and custom status kept in the account's settings.
    pub status_settings: Option<crate::status::StatusSettings>,
    /// The account's current status across its sessions.
    pub status: Status,
}

impl<'de> Deserialize<'de> for Ready {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Session {
            #[serde(default)]
            status: Status,
        }
        #[derive(Deserialize)]
        struct Raw {
            session_id: String,
            #[serde(default)]
            resume_gateway_url: Option<String>,
            user: User,
            #[serde(default, deserialize_with = "lenient_vec")]
            guilds: Vec<Guild>,
            #[serde(default, deserialize_with = "lenient_vec")]
            private_channels: Vec<Channel>,
            #[serde(default, deserialize_with = "read_states")]
            read_state: Vec<ReadState>,
            #[serde(default, deserialize_with = "lenient_vec")]
            relationships: Vec<Relationship>,
            #[serde(default, deserialize_with = "versioned")]
            user_guild_settings: Vec<UserGuildSettings>,
            #[serde(default, deserialize_with = "lenient_vec")]
            users: Vec<User>,
            #[serde(default, deserialize_with = "lenient_vec")]
            merged_members: Vec<Vec<Member>>,
            #[serde(default, deserialize_with = "lenient_vec")]
            presences: Vec<Presence>,
            #[serde(default, deserialize_with = "lenient_vec")]
            sessions: Vec<Session>,
            #[serde(default, deserialize_with = "lenient_option")]
            user_settings_proto: Option<String>,
            #[serde(default)]
            user_settings: Option<Value>,
        }

        let mut raw = Raw::deserialize(deserializer)?;
        let users: HashMap<Id, User> = raw.users.drain(..).map(|u| (u.id, u)).collect();
        let user = |id: Id| {
            users.get(&id).cloned().unwrap_or(User {
                id,
                ..User::default()
            })
        };
        for channel in &mut raw.private_channels {
            if channel.recipients.is_empty() {
                channel.recipients = channel.recipient_ids.iter().map(|id| user(*id)).collect();
            }
        }
        for relationship in &mut raw.relationships {
            if relationship.user.is_none() {
                relationship.user = Some(user(relationship.id));
            }
        }
        for (guild, members) in raw.guilds.iter_mut().zip(raw.merged_members) {
            guild.members.extend(members);
        }
        for guild in &mut raw.guilds {
            for member in &mut guild.members {
                if member.user.is_none()
                    && let Some(id) = member.user_id
                {
                    member.user = users.get(&id).cloned();
                }
            }
        }
        Ok(Ready {
            session_id: raw.session_id,
            resume_gateway_url: raw.resume_gateway_url,
            user: raw.user,
            guilds: raw.guilds,
            private_channels: raw.private_channels,
            read_state: raw.read_state,
            relationships: raw.relationships,
            user_guild_settings: raw.user_guild_settings,
            presences: raw.presences,
            status_settings: raw
                .user_settings_proto
                .as_deref()
                .and_then(crate::status::StatusSettings::from_settings_proto),
            guild_folders: raw
                .user_settings_proto
                .as_deref()
                .and_then(GuildFolders::from_settings_proto)
                .or_else(|| {
                    raw.user_settings
                        .as_ref()
                        .and_then(GuildFolders::from_legacy)
                }),
            status: raw.sessions.first().map(|s| s.status).unwrap_or_default(),
        })
    }
}

/// The less urgent half of the startup data, sent right after [`Ready`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadySupplemental {
    pub presences: Vec<Presence>,
    pub voice_states: Vec<VoiceState>,
    pub members: Vec<(Id, Vec<Member>)>,
    pub private_channels: Vec<Channel>,
}

impl<'de> Deserialize<'de> for ReadySupplemental {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct SupplementalGuild {
            id: Id,
            #[serde(default, deserialize_with = "lenient_vec")]
            voice_states: Vec<VoiceState>,
        }
        #[derive(Deserialize, Default)]
        struct Merged {
            #[serde(default, deserialize_with = "lenient_vec")]
            friends: Vec<Presence>,
            #[serde(default, deserialize_with = "lenient_vec")]
            guilds: Vec<Vec<Presence>>,
        }
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default, deserialize_with = "lenient_vec")]
            guilds: Vec<SupplementalGuild>,
            #[serde(default, deserialize_with = "lenient_vec")]
            merged_members: Vec<Vec<Member>>,
            #[serde(default, deserialize_with = "null_default")]
            merged_presences: Merged,
            #[serde(default, deserialize_with = "lenient_vec")]
            lazy_private_channels: Vec<Channel>,
        }

        let raw = Raw::deserialize(deserializer)?;
        let ids: Vec<Id> = raw.guilds.iter().map(|g| g.id).collect();
        let mut presences = raw.merged_presences.friends;
        for (guild, list) in ids.iter().zip(raw.merged_presences.guilds) {
            presences.extend(list.into_iter().map(|mut presence| {
                presence.guild_id = Some(*guild);
                presence
            }));
        }
        let mut voice_states = Vec::new();
        for guild in raw.guilds {
            voice_states.extend(guild.voice_states.into_iter().map(|mut state| {
                state.guild_id = Some(guild.id);
                state
            }));
        }
        Ok(ReadySupplemental {
            presences,
            voice_states,
            members: ids.into_iter().zip(raw.merged_members).collect(),
            private_channels: raw.lazy_private_channels,
        })
    }
}

/// Accepts both a bare array and the versioned `{"entries": [...]}` form.
fn versioned<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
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
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect())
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
    #[serde(default, deserialize_with = "optional_lenient_vec")]
    pub reactions: Option<Vec<Reaction>>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub flags: Option<u64>,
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
