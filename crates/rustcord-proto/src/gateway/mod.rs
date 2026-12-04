//! Gateway (WebSocket) protocol.

pub mod conn;
mod event;
mod opcode;
mod payload;
mod session;

pub use event::{Event, MessageUpdate, ReadState, Ready};
pub use opcode::Opcode;
pub use payload::{Identify, IdentifyProperties, Incoming, Outgoing};
pub use session::{Action, FatalReason, Session};
