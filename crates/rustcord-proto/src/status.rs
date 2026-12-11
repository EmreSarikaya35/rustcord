//! The account's status and custom status.
//!
//! Like the server folders, Discord keeps both in the account's settings
//! (`PreloadedUserSettings`, field 11). Only that field is read and written
//! here, and what it carries beyond the status and the custom status is kept
//! as it came.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::Id;
use crate::folders::{Reader, Wire, put_bytes, put_varint, wrapped_string};

/// Field of `PreloadedUserSettings` that holds the status.
const STATUS_FIELD: u32 = 11;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusSettings {
    /// `online`, `idle`, `dnd` or `invisible`.
    pub status: Option<String>,
    pub custom: Option<CustomStatus>,
    /// Fields this client does not know, as they were received.
    extra: Vec<u8>,
}

/// The line of text (and emoji) under a name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomStatus {
    pub text: String,
    pub emoji_id: Option<Id>,
    pub emoji_name: Option<String>,
    /// When it clears itself, in milliseconds since 1970; 0 for never.
    pub expires_at_ms: u64,
    pub created_at_ms: u64,
    extra: Vec<u8>,
}

impl CustomStatus {
    pub fn new(text: String, emoji_name: Option<String>, expires_at_ms: u64, now_ms: u64) -> Self {
        Self {
            text,
            emoji_id: None,
            emoji_name,
            expires_at_ms,
            created_at_ms: now_ms,
            extra: Vec::new(),
        }
    }

    pub fn is_expired(&self, now_ms: u64) -> bool {
        self.expires_at_ms != 0 && self.expires_at_ms <= now_ms
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut custom = Self::default();
        let mut reader = Reader(bytes);
        while let Some(field) = reader.field()? {
            match (field.number, field.wire) {
                (1, Wire::Bytes(text)) => custom.text = String::from_utf8(text.to_vec()).ok()?,
                (2, Wire::Fixed64(id)) => custom.emoji_id = (id != 0).then_some(Id(id)),
                (3, Wire::Bytes(name)) => {
                    let name = String::from_utf8(name.to_vec()).ok()?;
                    custom.emoji_name = (!name.is_empty()).then_some(name);
                }
                (4, Wire::Fixed64(at)) => custom.expires_at_ms = at,
                (5, Wire::Fixed64(at)) => custom.created_at_ms = at,
                _ => custom.extra.extend_from_slice(field.raw),
            }
        }
        Some(custom)
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if !self.text.is_empty() {
            put_bytes(&mut out, 1, self.text.as_bytes());
        }
        if let Some(id) = self.emoji_id {
            put_fixed64(&mut out, 2, id.0);
        }
        if let Some(name) = &self.emoji_name {
            put_bytes(&mut out, 3, name.as_bytes());
        }
        if self.expires_at_ms != 0 {
            put_fixed64(&mut out, 4, self.expires_at_ms);
        }
        if self.created_at_ms != 0 {
            put_fixed64(&mut out, 5, self.created_at_ms);
        }
        out.extend_from_slice(&self.extra);
        out
    }
}

fn put_fixed64(out: &mut Vec<u8>, field: u32, value: u64) {
    put_varint(out, u64::from(field) << 3 | 1);
    out.extend_from_slice(&value.to_le_bytes());
}

impl StatusSettings {
    /// Reads the status out of base64 encoded account settings. `None` when
    /// the settings say nothing about it, or cannot be read.
    pub fn from_settings_proto(encoded: &str) -> Option<Self> {
        let bytes = STANDARD.decode(encoded.trim()).ok()?;
        let mut found = None;
        let mut reader = Reader(&bytes);
        while let Some(field) = reader.field()? {
            if let (STATUS_FIELD, Wire::Bytes(body)) = (field.number, field.wire) {
                found = Some(Self::decode(body)?);
            }
        }
        found
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut settings = Self::default();
        let mut reader = Reader(bytes);
        while let Some(field) = reader.field()? {
            match (field.number, field.wire) {
                (1, Wire::Bytes(status)) => settings.status = Some(wrapped_string(status)?),
                (2, Wire::Bytes(custom)) => settings.custom = Some(CustomStatus::decode(custom)?),
                _ => settings.extra.extend_from_slice(field.raw),
            }
        }
        Some(settings)
    }

    /// Whether what was read looks the way this code expects: the status is
    /// one of the four Discord knows. Settings that do not pass are never
    /// written back, so a change in Discord's layout cannot make this client
    /// damage them.
    pub fn is_understood(&self) -> bool {
        matches!(
            self.status.as_deref(),
            Some("online" | "idle" | "dnd" | "invisible")
        )
    }

    /// Account settings holding only the status, base64 encoded, as sent to
    /// Discord to change it.
    pub fn to_settings_proto(&self) -> String {
        let mut body = Vec::new();
        if let Some(status) = &self.status {
            let mut wrapped = Vec::new();
            put_bytes(&mut wrapped, 1, status.as_bytes());
            put_bytes(&mut body, 1, &wrapped);
        }
        if let Some(custom) = &self.custom {
            put_bytes(&mut body, 2, &custom.encode());
        }
        body.extend_from_slice(&self.extra);
        let mut out = Vec::new();
        put_bytes(&mut out, STATUS_FIELD, &body);
        STANDARD.encode(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_and_custom_status_survive_a_round_trip_with_unknown_fields() {
        // status = "dnd", custom status with an unknown field 9, an unknown
        // field 3 (show current game) beside them, and another settings field.
        let mut wrapped = Vec::new();
        put_bytes(&mut wrapped, 1, b"dnd");
        let mut custom = Vec::new();
        put_bytes(&mut custom, 1, "çay molası".as_bytes());
        put_bytes(&mut custom, 3, "☕".as_bytes());
        put_fixed64(&mut custom, 4, 1_800_000_000_000);
        put_bytes(&mut custom, 9, b"x");
        let mut body = Vec::new();
        put_bytes(&mut body, 1, &wrapped);
        put_bytes(&mut body, 2, &custom);
        put_bytes(&mut body, 3, &[8, 1]);
        let mut settings = Vec::new();
        put_bytes(&mut settings, 14, &[]);
        put_bytes(&mut settings, STATUS_FIELD, &body);

        let read = StatusSettings::from_settings_proto(&STANDARD.encode(&settings)).unwrap();
        assert!(read.is_understood());
        assert_eq!(read.status.as_deref(), Some("dnd"));
        let status = read.custom.as_ref().unwrap();
        assert_eq!(status.text, "çay molası");
        assert_eq!(status.emoji_name.as_deref(), Some("☕"));
        assert!(status.is_expired(1_800_000_000_000));
        assert!(!status.is_expired(1_700_000_000_000));

        // Written back, only the status field is there and nothing in it is lost.
        let written = STANDARD.decode(read.to_settings_proto()).unwrap();
        let mut expected = Vec::new();
        put_bytes(&mut expected, STATUS_FIELD, &body);
        assert_eq!(written, expected);
    }

    #[test]
    fn settings_in_an_unexpected_shape_are_not_understood() {
        let mut body = Vec::new();
        put_bytes(&mut body, 1, &[0xff]);
        let mut settings = Vec::new();
        put_bytes(&mut settings, STATUS_FIELD, &body);
        assert!(StatusSettings::from_settings_proto(&STANDARD.encode(&settings)).is_none());

        let mut wrapped = Vec::new();
        put_bytes(&mut wrapped, 1, b"something new");
        let mut body = Vec::new();
        put_bytes(&mut body, 1, &wrapped);
        let mut settings = Vec::new();
        put_bytes(&mut settings, STATUS_FIELD, &body);
        let read = StatusSettings::from_settings_proto(&STANDARD.encode(&settings)).unwrap();
        assert!(!read.is_understood());
        assert!(StatusSettings::from_settings_proto("not base64!").is_none());
    }
}
