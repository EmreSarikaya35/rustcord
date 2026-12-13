//! Gateway (WebSocket) protocol.

pub mod conn;
mod event;
mod opcode;
mod payload;
mod session;

pub use event::{
    Call, ChannelUnread, Event, MemberListGroup, MemberListItem, MemberListOp, MemberListUpdate,
    MessageUpdate, PassiveUpdate, ReactionEvent, ReadState, Ready, ReadySupplemental, StreamKey,
    StreamServer, VoiceServer,
};
pub use opcode::Opcode;
pub use payload::{GuildSubscription, Identify, Incoming, Listening, Outgoing};
pub use session::{Action, FatalReason, Session};
