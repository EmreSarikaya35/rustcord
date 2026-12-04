//! Gateway (WebSocket) protocol.

mod event;
mod opcode;
mod payload;

pub use event::{Event, MessageUpdate, ReadState, Ready};
pub use opcode::Opcode;
pub use payload::{Identify, IdentifyProperties, Incoming, Outgoing};
