use serde::{Deserialize, Serialize};

use crate::Id;
use crate::model::User;
use crate::model::lenient::{int_enum, lenient_option, lenient_vec, null_default};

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
}
