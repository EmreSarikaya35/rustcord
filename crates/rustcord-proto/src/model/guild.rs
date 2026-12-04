use serde::{Deserialize, Serialize};

use crate::Id;
use crate::model::Channel;
use crate::model::lenient::lenient_vec;

/// A server.
///
/// User-account payloads sometimes nest metadata such as the name and icon
/// under a `properties` object; both shapes are accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Guild {
    pub id: Id,
    pub name: String,
    pub icon: Option<String>,
    pub channels: Vec<Channel>,
    pub unavailable: bool,
}

#[derive(Deserialize, Default)]
struct Properties {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<String>,
}

#[derive(Deserialize)]
struct RawGuild {
    id: Id,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    properties: Option<Properties>,
    #[serde(default, deserialize_with = "lenient_vec")]
    channels: Vec<Channel>,
    #[serde(default)]
    unavailable: Option<bool>,
}

impl<'de> Deserialize<'de> for Guild {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawGuild::deserialize(deserializer)?;
        let props = raw.properties.unwrap_or_default();
        Ok(Guild {
            id: raw.id,
            name: raw.name.or(props.name).unwrap_or_default(),
            icon: raw.icon.or(props.icon),
            channels: raw.channels,
            unavailable: raw.unavailable.unwrap_or(false),
        })
    }
}
