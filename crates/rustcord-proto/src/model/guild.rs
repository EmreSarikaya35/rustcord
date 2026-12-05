use serde::{Deserialize, Serialize};

use crate::Id;
use crate::model::lenient::{lenient_option, lenient_vec, null_default};
use crate::model::{Channel, Role, User, VoiceState};

/// A server.
///
/// User-account payloads sometimes nest metadata such as the name and icon
/// under a `properties` object; both shapes are accepted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Guild {
    pub id: Id,
    pub name: String,
    pub icon: Option<String>,
    pub owner_id: Option<Id>,
    pub channels: Vec<Channel>,
    /// Active threads the user has joined.
    pub threads: Vec<Channel>,
    pub roles: Vec<Role>,
    pub emojis: Vec<Emoji>,
    pub stickers: Vec<Sticker>,
    /// Only a few members are sent up front: at least the user themselves.
    pub members: Vec<Member>,
    pub voice_states: Vec<VoiceState>,
    pub member_count: u32,
    pub unavailable: bool,
}

#[derive(Deserialize, Default)]
struct Properties {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default, deserialize_with = "lenient_option")]
    owner_id: Option<Id>,
}

#[derive(Deserialize)]
struct RawGuild {
    id: Id,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default, deserialize_with = "lenient_option")]
    owner_id: Option<Id>,
    #[serde(default)]
    properties: Option<Properties>,
    #[serde(default, deserialize_with = "lenient_vec")]
    channels: Vec<Channel>,
    #[serde(default, deserialize_with = "lenient_vec")]
    threads: Vec<Channel>,
    #[serde(default, deserialize_with = "lenient_vec")]
    roles: Vec<Role>,
    #[serde(default, deserialize_with = "lenient_vec")]
    emojis: Vec<Emoji>,
    #[serde(default, deserialize_with = "lenient_vec")]
    stickers: Vec<Sticker>,
    #[serde(default, deserialize_with = "lenient_vec")]
    members: Vec<Member>,
    #[serde(default, deserialize_with = "lenient_vec")]
    voice_states: Vec<VoiceState>,
    #[serde(default, deserialize_with = "null_default")]
    member_count: u32,
    #[serde(default)]
    unavailable: Option<bool>,
}

impl<'de> Deserialize<'de> for Guild {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawGuild::deserialize(deserializer)?;
        let props = raw.properties.unwrap_or_default();
        let mut voice_states = raw.voice_states;
        for state in &mut voice_states {
            state.guild_id = Some(raw.id);
        }
        Ok(Guild {
            id: raw.id,
            name: raw.name.or(props.name).unwrap_or_default(),
            icon: raw.icon.or(props.icon),
            owner_id: raw.owner_id.or(props.owner_id),
            channels: raw.channels,
            threads: raw.threads,
            roles: raw.roles,
            emojis: raw.emojis,
            stickers: raw.stickers,
            members: raw.members,
            voice_states,
            member_count: raw.member_count,
            unavailable: raw.unavailable.unwrap_or(false),
        })
    }
}

/// A user's membership of a server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Member {
    /// Absent in deduplicated payloads, where only `user_id` is sent, and in
    /// the member attached to a message, whose user is the author.
    #[serde(default, deserialize_with = "lenient_option")]
    pub user: Option<User>,
    #[serde(default, deserialize_with = "lenient_option")]
    pub user_id: Option<Id>,
    #[serde(default)]
    pub nick: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub roles: Vec<Id>,
    /// Server-specific avatar hash.
    #[serde(default)]
    pub avatar: Option<String>,
    /// Until when the member is timed out, as an ISO 8601 time.
    #[serde(default)]
    pub communication_disabled_until: Option<String>,
}

impl Member {
    pub fn id(&self) -> Option<Id> {
        self.user_id.or(self.user.as_ref().map(|user| user.id))
    }
}

/// A sticker of a server or of one of Discord's own packs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Sticker {
    pub id: Id,
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    /// Words the sticker is found by, separated by commas.
    #[serde(default, deserialize_with = "null_default")]
    pub tags: String,
    /// 1 PNG, 2 APNG, 3 Lottie, 4 GIF.
    #[serde(default, deserialize_with = "null_default")]
    pub format_type: u8,
    /// Whether the server may still use it (it may have lost boosts).
    #[serde(default)]
    pub available: Option<bool>,
}

impl Sticker {
    /// Lottie stickers are animations in a format of their own, not pictures.
    pub fn is_picture(&self) -> bool {
        self.format_type != 3 && self.available != Some(false)
    }
}

/// A custom or unicode emoji. Unicode emoji have no id and carry the
/// character itself as the name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct Emoji {
    #[serde(default, deserialize_with = "lenient_option")]
    pub id: Option<Id>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub animated: bool,
}
