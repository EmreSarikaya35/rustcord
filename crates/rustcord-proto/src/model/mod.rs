//! Data models shared by the gateway and REST layers.

mod channel;
mod guild;
pub(crate) mod lenient;
mod message;
mod user;

pub use channel::{Channel, ChannelKind};
pub use guild::Guild;
pub use message::{Attachment, Embed, Message, MessageKind, StickerItem};
pub use user::User;
