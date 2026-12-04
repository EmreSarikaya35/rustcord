//! HTTP API client.

mod client;
mod error;
mod ratelimit;

pub use client::{Client, CreateMessage};
pub use error::RestError;

/// Base URL of the HTTP API.
pub const DEFAULT_BASE_URL: &str = "https://discord.com/api/v9";
