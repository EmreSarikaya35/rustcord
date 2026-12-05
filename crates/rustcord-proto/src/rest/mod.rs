//! HTTP API client.

mod client;
mod error;
mod ratelimit;

pub use client::{
    AuditEntry, Ban, Client, CreateMessage, Login, Profile, SearchPage, Upload, login, login_totp,
    remote_auth_login,
};
pub use error::RestError;

/// Base URL of the HTTP API.
pub const DEFAULT_BASE_URL: &str = "https://discord.com/api/v9";
