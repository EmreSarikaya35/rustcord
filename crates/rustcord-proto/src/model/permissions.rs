use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::Id;
use crate::model::lenient::{int_enum, lenient_option};

/// A permission bit set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub struct Permissions(pub u64);

impl Permissions {
    pub const CREATE_INSTANT_INVITE: Self = Self(1 << 0);
    pub const KICK_MEMBERS: Self = Self(1 << 1);
    pub const BAN_MEMBERS: Self = Self(1 << 2);
    pub const MANAGE_CHANNELS: Self = Self(1 << 4);
    pub const MANAGE_GUILD: Self = Self(1 << 5);
    pub const VIEW_AUDIT_LOG: Self = Self(1 << 7);
    pub const MANAGE_NICKNAMES: Self = Self(1 << 27);
    pub const MANAGE_ROLES: Self = Self(1 << 28);
    pub const MODERATE_MEMBERS: Self = Self(1 << 40);
    pub const ADMINISTRATOR: Self = Self(1 << 3);
    pub const ADD_REACTIONS: Self = Self(1 << 6);
    pub const STREAM: Self = Self(1 << 9);
    pub const VIEW_CHANNEL: Self = Self(1 << 10);
    pub const SEND_MESSAGES: Self = Self(1 << 11);
    pub const MANAGE_MESSAGES: Self = Self(1 << 13);
    pub const EMBED_LINKS: Self = Self(1 << 14);
    pub const ATTACH_FILES: Self = Self(1 << 15);
    pub const READ_MESSAGE_HISTORY: Self = Self(1 << 16);
    pub const MENTION_EVERYONE: Self = Self(1 << 17);
    pub const CONNECT: Self = Self(1 << 20);
    pub const SPEAK: Self = Self(1 << 21);
    pub const MUTE_MEMBERS: Self = Self(1 << 22);
    pub const DEAFEN_MEMBERS: Self = Self(1 << 23);
    pub const MOVE_MEMBERS: Self = Self(1 << 24);
    pub const SEND_MESSAGES_IN_THREADS: Self = Self(1 << 38);
    pub const ALL: Self = Self(u64::MAX);

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The effective permissions of a member in a channel.
    ///
    /// `roles` are all roles of the server, `member_roles` the ids of the
    /// roles the member has (the `@everyone` role, whose id equals the server
    /// id, is always applied), `overwrites` those of the channel.
    pub fn compute(
        guild_id: Id,
        owner_id: Option<Id>,
        member_id: Id,
        member_roles: &[Id],
        roles: &[Role],
        overwrites: &[Overwrite],
    ) -> Self {
        if owner_id == Some(member_id) {
            return Self::ALL;
        }
        let has_role = |id: Id| id == guild_id || member_roles.contains(&id);
        let mut base = roles
            .iter()
            .filter(|role| has_role(role.id))
            .fold(0u64, |bits, role| bits | role.permissions.0);
        if base & Self::ADMINISTRATOR.0 != 0 {
            return Self::ALL;
        }

        if let Some(everyone) = overwrites.iter().find(|o| o.id == guild_id) {
            base = (base & !everyone.deny.0) | everyone.allow.0;
        }
        let (mut allow, mut deny) = (0u64, 0u64);
        for overwrite in overwrites {
            if overwrite.kind == OverwriteKind::Role
                && overwrite.id != guild_id
                && has_role(overwrite.id)
            {
                allow |= overwrite.allow.0;
                deny |= overwrite.deny.0;
            }
        }
        base = (base & !deny) | allow;
        if let Some(own) = overwrites
            .iter()
            .find(|o| o.kind == OverwriteKind::Member && o.id == member_id)
        {
            base = (base & !own.deny.0) | own.allow.0;
        }
        Self(base)
    }
}

impl<'de> Deserialize<'de> for Permissions {
    /// Accepts the decimal string Discord sends as well as a plain number.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(match Value::deserialize(deserializer)? {
            Value::String(text) => text.parse().unwrap_or(0),
            Value::Number(number) => number.as_u64().unwrap_or(0),
            _ => 0,
        }))
    }
}

int_enum! {
    pub enum OverwriteKind: u8 {
        Role = 0,
        Member = 1,
    }
}

/// A per-channel permission exception for a role or a member.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Overwrite {
    pub id: Id,
    #[serde(rename = "type", deserialize_with = "overwrite_kind")]
    pub kind: OverwriteKind,
    #[serde(default)]
    pub allow: Permissions,
    #[serde(default)]
    pub deny: Permissions,
}

/// Old payloads spell the kind as `"role"` / `"member"`.
fn overwrite_kind<'de, D: Deserializer<'de>>(deserializer: D) -> Result<OverwriteKind, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(text) if text == "member" || text == "1" => OverwriteKind::Member,
        Value::Number(number) => OverwriteKind::from_raw(number.as_u64().unwrap_or(0) as u8),
        _ => OverwriteKind::Role,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Role {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    /// RGB color, 0 for none.
    #[serde(default)]
    pub color: u32,
    #[serde(default)]
    pub position: i32,
    #[serde(default)]
    pub permissions: Permissions,
    /// Whether members with this role are listed separately.
    #[serde(default)]
    pub hoist: bool,
    #[serde(default, deserialize_with = "lenient_option")]
    pub icon: Option<String>,
    /// Whether the role belongs to a bot or an integration and cannot be
    /// given to people.
    #[serde(default)]
    pub managed: bool,
    /// Whether anyone may mention the role.
    #[serde(default)]
    pub mentionable: bool,
}
