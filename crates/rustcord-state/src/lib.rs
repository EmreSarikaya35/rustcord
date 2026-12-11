//! In-memory client state: applies gateway events and reports what changed.
//!
//! The store is plain data with no I/O and no locking. The application owns
//! one, feeds it every gateway event, and redraws whatever the returned
//! [`Change`]s name.

mod arrange;
mod messages;
mod store;

pub use arrange::{Place, move_folder, move_guild};
pub use messages::MAX_MESSAGES_PER_CHANNEL;
pub use store::{Change, GuildSummary, MemberInfo, MemberList, MemberRow, Store, TYPING_TIMEOUT};
