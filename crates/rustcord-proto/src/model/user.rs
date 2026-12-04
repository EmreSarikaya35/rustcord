use serde::{Deserialize, Serialize};

use crate::Id;
use crate::model::lenient::null_default;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct User {
    pub id: Id,
    #[serde(default, deserialize_with = "null_default")]
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub bot: bool,
    /// Legacy four-digit tag; `"0"` or absent for migrated accounts.
    #[serde(default)]
    pub discriminator: Option<String>,
}

impl User {
    /// The name shown in the UI: the global display name when set, otherwise
    /// the username.
    pub fn display_name(&self) -> &str {
        match self.global_name.as_deref() {
            Some(name) if !name.is_empty() => name,
            _ => &self.username,
        }
    }
}
