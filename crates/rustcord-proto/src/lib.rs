//! Discord gateway, REST and data models.
//!
//! This crate knows nothing about the UI. Everything it deserializes is
//! tolerant of unknown fields, unknown enum values and unknown events, because
//! the user-account API is undocumented and changes without notice.

pub mod client;
pub mod error;
pub mod folders;
pub mod gateway;
pub mod id;
pub mod markdown;
pub mod model;
pub mod remote_auth;
pub mod rest;
pub mod status;

pub use error::ProtoError;
pub use id::Id;
