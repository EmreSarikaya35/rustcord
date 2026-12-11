//! The order of the server bar and its folders.
//!
//! Discord keeps both in the account's settings, a protobuf message
//! (`PreloadedUserSettings`, field 14) that arrives base64 encoded. Only that
//! one field is read and written here; whatever else a folder carries is kept
//! as it came, so writing the order back loses nothing.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use crate::Id;

/// Field of `PreloadedUserSettings` that holds the folders.
const GUILD_FOLDERS_FIELD: u32 = 14;

/// One place of the server bar: a folder, or a single server when `id` is
/// `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuildFolder {
    pub id: Option<i64>,
    pub name: Option<String>,
    /// The folder's color as 0xRRGGBB.
    pub color: Option<u64>,
    pub guild_ids: Vec<Id>,
    /// Fields this client does not know, as they were received.
    extra: Vec<u8>,
}

impl GuildFolder {
    pub fn single(guild: Id) -> Self {
        Self {
            guild_ids: vec![guild],
            ..Self::default()
        }
    }

    pub fn folder(id: i64, name: Option<String>, color: Option<u64>, guild_ids: Vec<Id>) -> Self {
        Self {
            id: Some(id),
            name,
            color,
            guild_ids,
            extra: Vec::new(),
        }
    }
}

/// The server bar from top to bottom.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuildFolders {
    pub folders: Vec<GuildFolder>,
    /// Whether the flat list of positions was sent along; it is then also
    /// written back.
    has_positions: bool,
    extra: Vec<u8>,
}

impl GuildFolders {
    pub fn new(folders: Vec<GuildFolder>) -> Self {
        Self {
            folders,
            ..Self::default()
        }
    }

    /// The same settings with another arrangement: what Discord sent beside
    /// the folders themselves is kept.
    #[must_use]
    pub fn with_folders(&self, folders: Vec<GuildFolder>) -> Self {
        Self {
            folders,
            has_positions: self.has_positions,
            extra: self.extra.clone(),
        }
    }

    /// Reads the folders out of base64 encoded account settings. `None` when
    /// the settings do not say anything about folders, or cannot be read.
    pub fn from_settings_proto(encoded: &str) -> Option<Self> {
        let bytes = STANDARD.decode(encoded.trim()).ok()?;
        let mut found = None;
        let mut reader = Reader(&bytes);
        while let Some(field) = reader.field()? {
            if let (GUILD_FOLDERS_FIELD, Wire::Bytes(body)) = (field.number, field.wire) {
                // A field sent twice: the later one wins.
                found = Some(Self::decode(body)?);
            }
        }
        found
    }

    /// Reads the folders of the older JSON settings (`guild_folders`, or only
    /// `guild_positions`).
    pub fn from_legacy(settings: &Value) -> Option<Self> {
        let id = |value: &Value| -> Option<Id> {
            match value {
                Value::String(text) => text.parse().ok().map(Id),
                Value::Number(number) => number.as_u64().map(Id),
                _ => None,
            }
        };
        if let Some(folders) = settings.get("guild_folders").and_then(Value::as_array)
            && !folders.is_empty()
        {
            let folders = folders
                .iter()
                .map(|folder| GuildFolder {
                    id: folder.get("id").and_then(|v| match v {
                        Value::String(text) => text.parse().ok(),
                        other => other.as_i64(),
                    }),
                    name: folder
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    color: folder.get("color").and_then(Value::as_u64),
                    guild_ids: folder
                        .get("guild_ids")
                        .and_then(Value::as_array)
                        .map(|ids| ids.iter().filter_map(id).collect())
                        .unwrap_or_default(),
                    extra: Vec::new(),
                })
                .collect();
            return Some(Self::new(folders));
        }
        let positions = settings.get("guild_positions").and_then(Value::as_array)?;
        if positions.is_empty() {
            return None;
        }
        Some(Self::new(
            positions
                .iter()
                .filter_map(id)
                .map(GuildFolder::single)
                .collect(),
        ))
    }

    /// Account settings that carry nothing but the folders, base64 encoded:
    /// the form in which a change is sent to Discord.
    pub fn to_settings_proto(&self) -> String {
        let mut out = Vec::new();
        put_bytes(&mut out, GUILD_FOLDERS_FIELD, &self.encode());
        STANDARD.encode(out)
    }

    /// Every server in bar order.
    pub fn guild_ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.folders
            .iter()
            .flat_map(|f| f.guild_ids.iter().copied())
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut folders = Self::default();
        let mut reader = Reader(bytes);
        while let Some(field) = reader.field()? {
            match (field.number, field.wire) {
                (1, Wire::Bytes(body)) => folders.folders.push(GuildFolder::decode(body)?),
                // The flat list repeats what the folders say; it is rebuilt
                // from them when written.
                (2, Wire::Bytes(_) | Wire::Fixed64(_)) => folders.has_positions = true,
                _ => folders.extra.extend_from_slice(field.raw),
            }
        }
        Some(folders)
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for folder in &self.folders {
            put_bytes(&mut out, 1, &folder.encode());
        }
        if self.has_positions {
            let ids: Vec<Id> = self.guild_ids().collect();
            put_ids(&mut out, 2, &ids);
        }
        out.extend_from_slice(&self.extra);
        out
    }
}

impl GuildFolder {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut folder = Self::default();
        let mut reader = Reader(bytes);
        while let Some(field) = reader.field()? {
            match (field.number, field.wire) {
                (1, Wire::Bytes(mut packed)) => {
                    while packed.len() >= 8 {
                        let (id, rest) = packed.split_at(8);
                        folder
                            .guild_ids
                            .push(Id(u64::from_le_bytes(id.try_into().ok()?)));
                        packed = rest;
                    }
                }
                (1, Wire::Fixed64(id)) => folder.guild_ids.push(Id(id)),
                (2, Wire::Bytes(body)) => folder.id = Some(wrapped_varint(body)? as i64),
                (3, Wire::Bytes(body)) => folder.name = Some(wrapped_string(body)?),
                (4, Wire::Bytes(body)) => folder.color = Some(wrapped_varint(body)?),
                _ => folder.extra.extend_from_slice(field.raw),
            }
        }
        Some(folder)
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put_ids(&mut out, 1, &self.guild_ids);
        if let Some(id) = self.id {
            put_bytes(&mut out, 2, &wrap_varint(id as u64));
        }
        if let Some(name) = &self.name {
            let mut inner = Vec::new();
            if !name.is_empty() {
                put_bytes(&mut inner, 1, name.as_bytes());
            }
            put_bytes(&mut out, 3, &inner);
        }
        if let Some(color) = self.color {
            put_bytes(&mut out, 4, &wrap_varint(color));
        }
        out.extend_from_slice(&self.extra);
        out
    }
}

/// The value of a wrapper message (`Int64Value` and its kin): field 1, or
/// zero when left out.
fn wrapped_varint(bytes: &[u8]) -> Option<u64> {
    let mut value = 0;
    let mut reader = Reader(bytes);
    while let Some(field) = reader.field()? {
        if let (1, Wire::Varint(found)) = (field.number, field.wire) {
            value = found;
        }
    }
    Some(value)
}

pub(crate) fn wrapped_string(bytes: &[u8]) -> Option<String> {
    let mut value = String::new();
    let mut reader = Reader(bytes);
    while let Some(field) = reader.field()? {
        if let (1, Wire::Bytes(found)) = (field.number, field.wire) {
            value = String::from_utf8(found.to_vec()).ok()?;
        }
    }
    Some(value)
}

fn wrap_varint(value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    // Zero is the default and is left out, as protobuf writers do.
    if value != 0 {
        put_varint(&mut out, 1 << 3);
        put_varint(&mut out, value);
    }
    out
}

pub(crate) fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

pub(crate) fn put_bytes(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    put_varint(out, u64::from(field) << 3 | 2);
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// A packed list of 64-bit ids; nothing when the list is empty.
fn put_ids(out: &mut Vec<u8>, field: u32, ids: &[Id]) {
    if ids.is_empty() {
        return;
    }
    put_varint(out, u64::from(field) << 3 | 2);
    put_varint(out, ids.len() as u64 * 8);
    for id in ids {
        out.extend_from_slice(&id.0.to_le_bytes());
    }
}

pub(crate) enum Wire<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32,
}

pub(crate) struct Field<'a> {
    pub(crate) number: u32,
    pub(crate) wire: Wire<'a>,
    /// The whole field, tag included.
    pub(crate) raw: &'a [u8],
}

/// Walks the fields of one protobuf message.
pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (byte, rest) = self.0.split_first()?;
            self.0 = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        if self.0.len() < len {
            return None;
        }
        let (taken, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(taken)
    }

    /// The next field: `Some(None)` at the end, `None` when the bytes are
    /// not a valid message.
    #[allow(clippy::option_option)]
    pub(crate) fn field(&mut self) -> Option<Option<Field<'a>>> {
        if self.0.is_empty() {
            return Some(None);
        }
        let start = self.0;
        let tag = self.varint()?;
        let number = u32::try_from(tag >> 3).ok()?;
        let wire = match tag & 7 {
            0 => Wire::Varint(self.varint()?),
            1 => Wire::Fixed64(u64::from_le_bytes(self.take(8)?.try_into().ok()?)),
            2 => {
                let len = usize::try_from(self.varint()?).ok()?;
                Wire::Bytes(self.take(len)?)
            }
            5 => {
                self.take(4)?;
                Wire::Fixed32
            }
            _ => return None,
        };
        let raw = &start[..start.len() - self.0.len()];
        Some(Some(Field { number, wire, raw }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings as the official client writes them: another field first, a
    /// single server, a named and colored folder, the flat positions and a
    /// folder field this client does not know.
    fn sample() -> Vec<u8> {
        let mut single = Vec::new();
        put_ids(&mut single, 1, &[Id(111)]);

        let mut folder = Vec::new();
        put_ids(&mut folder, 1, &[Id(222), Id(333)]);
        put_bytes(&mut folder, 2, &wrap_varint(4_000_000_000));
        let mut name = Vec::new();
        put_bytes(&mut name, 1, "Oyunlar".as_bytes());
        put_bytes(&mut folder, 3, &name);
        put_bytes(&mut folder, 4, &wrap_varint(0x5865F2));
        put_varint(&mut folder, 9 << 3);
        put_varint(&mut folder, 7);

        let mut folders = Vec::new();
        put_bytes(&mut folders, 1, &single);
        put_bytes(&mut folders, 1, &folder);
        put_ids(&mut folders, 2, &[Id(111), Id(222), Id(333)]);

        let mut settings = Vec::new();
        put_bytes(&mut settings, 1, &[0x08, 0x01]);
        put_bytes(&mut settings, GUILD_FOLDERS_FIELD, &folders);
        settings
    }

    #[test]
    fn reads_folders_from_settings() {
        let folders = GuildFolders::from_settings_proto(&STANDARD.encode(sample())).unwrap();
        assert_eq!(folders.folders.len(), 2);
        assert_eq!(folders.folders[0].id, None);
        assert_eq!(folders.folders[0].guild_ids, [Id(111)]);
        assert_eq!(folders.folders[1].id, Some(4_000_000_000));
        assert_eq!(folders.folders[1].name.as_deref(), Some("Oyunlar"));
        assert_eq!(folders.folders[1].color, Some(0x5865F2));
        assert_eq!(folders.folders[1].guild_ids, [Id(222), Id(333)]);
    }

    #[test]
    fn written_settings_carry_only_the_folders_and_lose_nothing() {
        let mut folders = GuildFolders::from_settings_proto(&STANDARD.encode(sample())).unwrap();
        folders.folders.swap(0, 1);
        let written = STANDARD.decode(folders.to_settings_proto()).unwrap();

        // Only field 14 is there.
        let mut reader = Reader(&written);
        let field = reader.field().unwrap().unwrap();
        assert_eq!(field.number, GUILD_FOLDERS_FIELD);
        assert!(reader.field().unwrap().is_none());

        let read = GuildFolders::from_settings_proto(&STANDARD.encode(&written)).unwrap();
        assert_eq!(read, folders);
        // The unknown folder field came through, and the flat positions
        // follow the new order.
        assert!(read.folders[0].extra == [9 << 3, 7]);
        let Wire::Bytes(body) = field.wire else {
            panic!("not a message")
        };
        let mut positions = Vec::new();
        put_ids(&mut positions, 2, &[Id(222), Id(333), Id(111)]);
        assert!(body.windows(positions.len()).any(|w| w == positions));
    }

    #[test]
    fn settings_without_folders_say_nothing() {
        let mut settings = Vec::new();
        put_bytes(&mut settings, 1, &[0x08, 0x01]);
        assert_eq!(
            GuildFolders::from_settings_proto(&STANDARD.encode(settings)),
            None
        );
        assert_eq!(GuildFolders::from_settings_proto(""), None);
        assert_eq!(GuildFolders::from_settings_proto("not base64!"), None);
        // Cut off in the middle.
        let cut = &sample()[..sample().len() - 3];
        assert_eq!(
            GuildFolders::from_settings_proto(&STANDARD.encode(cut)),
            None
        );
    }

    #[test]
    fn reads_the_older_json_settings() {
        let folders = GuildFolders::from_legacy(&serde_json::json!({
            "guild_folders": [
                {"id": null, "name": null, "color": null, "guild_ids": ["111"]},
                {"id": 42, "name": "Oyunlar", "color": 255, "guild_ids": ["222", "333"]}
            ],
            "guild_positions": ["111", "222", "333"]
        }))
        .unwrap();
        assert_eq!(folders.folders[0], GuildFolder::single(Id(111)));
        assert_eq!(folders.folders[1].id, Some(42));
        assert_eq!(folders.folders[1].guild_ids, [Id(222), Id(333)]);

        let flat = GuildFolders::from_legacy(&serde_json::json!({
            "guild_positions": ["5", "4"]
        }))
        .unwrap();
        assert_eq!(flat.guild_ids().collect::<Vec<_>>(), [Id(5), Id(4)]);
        assert_eq!(GuildFolders::from_legacy(&serde_json::json!({})), None);
    }
}
