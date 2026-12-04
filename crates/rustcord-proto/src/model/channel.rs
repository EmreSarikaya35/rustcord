use serde::{Deserialize, Serialize};

use crate::Id;
use crate::model::lenient::{int_enum, lenient_option, lenient_vec, null_default};
use crate::model::{Overwrite, User};

int_enum! {
    pub enum ChannelKind: u16 {
        GuildText = 0,
        Dm = 1,
        GuildVoice = 2,
        GroupDm = 3,
        GuildCategory = 4,
        GuildAnnouncement = 5,
        AnnouncementThread = 10,
        PublicThread = 11,
        PrivateThread = 12,
        GuildStageVoice = 13,
        GuildDirectory = 14,
        GuildForum = 15,
        GuildMedia = 16,
    }
}

impl ChannelKind {
    /// Whether messages can be read and written in this kind of channel.
    pub fn is_text_based(self) -> bool {
        !matches!(
            self,
            Self::GuildCategory | Self::GuildDirectory | Self::GuildForum | Self::GuildMedia
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Channel {
    pub id: Id,
    #[serde(rename = "type")]
    pub kind: ChannelKind,
    #[serde(default, deserialize_with = "lenient_option")]
    pub guild_id: Option<Id>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub position: i32,
    #[serde(default, deserialize_with = "lenient_option")]
    pub parent_id: Option<Id>,
    #[serde(default, deserialize_with = "lenient_option")]
    pub last_message_id: Option<Id>,
    #[serde(default)]
    pub topic: Option<String>,
    /// Other participants of a DM or group DM.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub recipients: Vec<User>,
    /// Participants by id, sent instead of `recipients` in deduplicated
    /// payloads.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub recipient_ids: Vec<Id>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub permission_overwrites: Vec<Overwrite>,
    /// Group DM icon hash.
    #[serde(default)]
    pub icon: Option<String>,
    /// Group DM owner or thread creator.
    #[serde(default, deserialize_with = "lenient_option")]
    pub owner_id: Option<Id>,
    #[serde(default, deserialize_with = "null_default")]
    pub nsfw: bool,
    /// Slow mode, in seconds.
    #[serde(default, deserialize_with = "null_default")]
    pub rate_limit_per_user: u32,
    /// Voice channel user limit, 0 for none.
    #[serde(default, deserialize_with = "null_default")]
    pub user_limit: u32,
    #[serde(default, deserialize_with = "lenient_option")]
    pub thread_metadata: Option<ThreadMetadata>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ThreadMetadata {
    #[serde(default, deserialize_with = "null_default")]
    pub archived: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub locked: bool,
}

impl ChannelKind {
    pub fn is_voice(self) -> bool {
        matches!(self, Self::GuildVoice | Self::GuildStageVoice)
    }

    pub fn is_thread(self) -> bool {
        matches!(
            self,
            Self::AnnouncementThread | Self::PublicThread | Self::PrivateThread
        )
    }

    pub fn is_private(self) -> bool {
        matches!(self, Self::Dm | Self::GroupDm)
    }
}
