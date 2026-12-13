//! Data models shared by the gateway and REST layers.

mod channel;
mod guild;
pub(crate) mod lenient;
mod message;
mod permissions;
mod presence;
mod user;

pub use channel::{Channel, ChannelKind, ThreadMetadata};
pub use guild::{Emoji, Guild, Member, Sticker};
pub use message::{
    Attachment, Embed, EmbedAuthor, EmbedField, EmbedFooter, EmbedMedia, EmbedProvider,
    FLAG_VOICE_MESSAGE, Message, MessageKind, MessageReference, Poll, PollAnswer, PollCount,
    PollMedia, PollResults, REFERENCE_FORWARD, Reaction, Snapshot, SnapshotMessage, StickerItem,
};
pub use permissions::{Overwrite, OverwriteKind, Permissions, Role};
pub use presence::{
    Activity, ActivityAssets, ActivityTimestamps, ChannelOverride, Presence, Relationship, Status,
    UserGuildSettings, VoiceState,
};
pub use user::User;
