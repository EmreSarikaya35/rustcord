//! HTTP API client.

mod client;
mod error;
mod ratelimit;

pub use client::{
    AuditEntry, Badge, Ban, Client, Connection, CreateMessage, Game, Gif, GifCategory, GifTrending,
    Login, MAX_BULK_ACK, Profile, SearchFilters, SearchPage, StickerPack, Upload, login,
    login_totp, remote_auth_login,
};
pub use error::RestError;

/// Base URL of the HTTP API.
pub const DEFAULT_BASE_URL: &str = "https://discord.com/api/v9";
