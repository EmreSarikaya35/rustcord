use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::Id;
use crate::model::lenient::{lenient_option, lenient_vec, null_default};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub enum Status {
    Online,
    Idle,
    Dnd,
    #[default]
    Offline,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Idle => "idle",
            Self::Dnd => "dnd",
            Self::Offline => "invisible",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "online" => Self::Online,
            "idle" => Self::Idle,
            "dnd" => Self::Dnd,
            _ => Self::Offline,
        }
    }
}

impl<'de> Deserialize<'de> for Status {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::String(text) => Self::parse(&text),
            _ => Self::Offline,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Presence {
    pub user_id: Id,
    pub guild_id: Option<Id>,
    pub status: Status,
    pub activities: Vec<Activity>,
}

impl<'de> Deserialize<'de> for Presence {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct UserRef {
            id: Id,
        }
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default, deserialize_with = "lenient_option")]
            user: Option<UserRef>,
            #[serde(default, deserialize_with = "lenient_option")]
            user_id: Option<Id>,
            #[serde(default, deserialize_with = "lenient_option")]
            guild_id: Option<Id>,
            #[serde(default)]
            status: Status,
            #[serde(default, deserialize_with = "lenient_vec")]
            activities: Vec<Activity>,
        }
        let raw = Raw::deserialize(deserializer)?;
        let user_id = raw
            .user_id
            .or(raw.user.map(|user| user.id))
            .ok_or_else(|| serde::de::Error::custom("presence without a user"))?;
        Ok(Presence {
            user_id,
            guild_id: raw.guild_id,
            status: raw.status,
            activities: raw.activities,
        })
    }
}

/// Something a user is doing: a game, a stream, a custom status.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Activity {
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    /// 0 playing, 1 streaming, 2 listening, 3 watching, 4 custom, 5 competing.
    #[serde(rename = "type", default, deserialize_with = "null_default")]
    pub kind: u8,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub details: Option<String>,
}

impl Activity {
    /// One line describing the activity, as shown under a user's name.
    pub fn summary(&self) -> String {
        match self.kind {
            0 => format!("Playing {}", self.name),
            1 => format!(
                "Streaming {}",
                self.details.as_deref().unwrap_or(&self.name)
            ),
            2 => format!("Listening to {}", self.name),
            3 => format!("Watching {}", self.name),
            4 => self.state.clone().unwrap_or_default(),
            5 => format!("Competing in {}", self.name),
            _ => self.name.clone(),
        }
    }
}

/// A user's connection to a voice channel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct VoiceState {
    #[serde(default, deserialize_with = "lenient_option")]
    pub guild_id: Option<Id>,
    /// `None` when the user left voice.
    #[serde(default, deserialize_with = "lenient_option")]
    pub channel_id: Option<Id>,
    pub user_id: Id,
    #[serde(default, deserialize_with = "null_default")]
    pub session_id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub mute: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub deaf: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub self_mute: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub self_deaf: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub self_video: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub self_stream: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub suppress: bool,
}

/// A friendship, block or pending friend request.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Relationship {
    /// The other user's id.
    pub id: Id,
    /// 1 friend, 2 blocked, 3 incoming request, 4 outgoing request.
    #[serde(rename = "type", default, deserialize_with = "null_default")]
    pub kind: u8,
    #[serde(default, deserialize_with = "lenient_option")]
    pub user: Option<crate::model::User>,
    #[serde(default)]
    pub nickname: Option<String>,
}

/// Notification settings of one server (or of DMs when `guild_id` is none).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UserGuildSettings {
    #[serde(default, deserialize_with = "lenient_option")]
    pub guild_id: Option<Id>,
    #[serde(default, deserialize_with = "null_default")]
    pub muted: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub suppress_everyone: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub suppress_roles: bool,
    /// 0 all messages, 1 only mentions, 2 nothing, 3 inherit.
    #[serde(default, deserialize_with = "null_default")]
    pub message_notifications: u8,
    #[serde(default, deserialize_with = "channel_overrides")]
    pub channel_overrides: Vec<ChannelOverride>,
    #[serde(default, deserialize_with = "lenient_option")]
    pub mute_config: Option<MuteConfig>,
}

/// For how long something is muted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct MuteConfig {
    /// When the mute ends, as an ISO 8601 time; none for "until turned off".
    #[serde(default, deserialize_with = "lenient_option")]
    pub end_time: Option<String>,
    /// The length that was chosen, in seconds; -1 for "until turned off".
    #[serde(default, deserialize_with = "null_default")]
    pub selected_time_window: i64,
}

impl MuteConfig {
    /// Whether the mute is over at `now_ms` (milliseconds since 1970).
    pub fn ended(&self, now_ms: u64) -> bool {
        self.end_time
            .as_deref()
            .and_then(iso_ms)
            .is_some_and(|end| end <= now_ms)
    }
}

/// Reads `2026-12-11T18:30:00.000000+00:00` (or `...Z`) as milliseconds
/// since 1970. Other offsets than UTC are not read.
fn iso_ms(time: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| time.get(range)?.parse::<u64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let zone = time
        .get(19..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if !matches!(zone, "Z" | "+00:00" | "") || !(1..=12).contains(&month) || year < 1970 {
        return None;
    }
    // Days since 1970 of a date in the Gregorian calendar.
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted / 400;
    let year_of_era = shifted - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = (era * 146_097 + day_of_era).checked_sub(719_468)?;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

impl UserGuildSettings {
    /// Whether the mute is on and has not run out.
    pub fn is_muted(&self) -> bool {
        self.muted && !self.mute_config.as_ref().is_some_and(|c| c.ended(now_ms()))
    }
}

impl ChannelOverride {
    /// Whether the mute is on and has not run out.
    pub fn is_muted(&self) -> bool {
        self.muted && !self.mute_config.as_ref().is_some_and(|c| c.ended(now_ms()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelOverride {
    pub channel_id: Id,
    #[serde(default, deserialize_with = "null_default")]
    pub muted: bool,
    #[serde(default = "inherit", deserialize_with = "null_inherit")]
    pub message_notifications: u8,
    #[serde(default, deserialize_with = "null_default")]
    pub collapsed: bool,
    #[serde(default, deserialize_with = "lenient_option")]
    pub mute_config: Option<MuteConfig>,
}

fn inherit() -> u8 {
    3
}

fn null_inherit<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    Ok(Option::<u8>::deserialize(deserializer)?.unwrap_or(3))
}

/// Overrides arrive either as an array or as a map keyed by channel id.
fn channel_overrides<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ChannelOverride>, D::Error> {
    let items = match Value::deserialize(deserializer)? {
        Value::Array(items) => items,
        Value::Object(map) => map.into_iter().map(|(_, value)| value).collect(),
        _ => Vec::new(),
    };
    Ok(items
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

#[cfg(test)]
mod mute_tests {
    use super::*;

    #[test]
    fn a_timed_mute_ends_at_its_end_time() {
        assert_eq!(iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            iso_ms("2026-12-11T18:30:00.123000+00:00"),
            Some(1_797_013_800_000)
        );
        assert_eq!(iso_ms("2024-02-29T00:00:00+00:00"), Some(1_709_164_800_000));
        assert_eq!(iso_ms("soon"), None);

        let settings: UserGuildSettings = serde_json::from_value(serde_json::json!({
            "guild_id": "1", "muted": true,
            "mute_config": {"end_time": "2020-01-01T00:00:00+00:00", "selected_time_window": 900},
            "channel_overrides": [
                {"channel_id": "2", "muted": true, "mute_config": {"end_time": null, "selected_time_window": -1}},
                {"channel_id": "3", "muted": true, "mute_config": {"end_time": "2999-01-01T00:00:00Z", "selected_time_window": 3600}},
                {"channel_id": "4", "muted": true}
            ]
        }))
        .unwrap();
        assert!(!settings.is_muted(), "a mute that ran out is over");
        assert!(
            settings
                .channel_overrides
                .iter()
                .all(ChannelOverride::is_muted)
        );
    }
}
