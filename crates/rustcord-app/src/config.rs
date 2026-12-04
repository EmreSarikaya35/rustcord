//! Where the app connects to, what it remembers between runs, and where the
//! account token is kept.

use std::path::PathBuf;

use rustcord_proto::gateway::conn::DEFAULT_GATEWAY_URL;
use rustcord_proto::rest::DEFAULT_BASE_URL;
use serde::{Deserialize, Serialize};

use crate::voice::VoicePrefs;

const DEFAULT_CDN_URL: &str = "https://cdn.discordapp.com";
const KEYRING_SERVICE: &str = "rustcord";
const KEYRING_USER: &str = "token";

/// Server addresses. The environment variables exist so the app can be
/// pointed at the mock server during development.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub api: String,
    pub gateway: String,
    pub cdn: String,
}

impl Endpoints {
    pub fn from_env() -> Self {
        let var = |name: &str, default: &str| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        Self {
            api: var("RUSTCORD_API_URL", DEFAULT_BASE_URL),
            gateway: var("RUSTCORD_GATEWAY_URL", DEFAULT_GATEWAY_URL),
            cdn: var("RUSTCORD_CDN_URL", DEFAULT_CDN_URL),
        }
    }

    /// Whether the app talks to something other than the real service. The
    /// stored token is neither read nor written then.
    pub fn is_custom(&self) -> bool {
        self.api != DEFAULT_BASE_URL
    }
}

/// Preferences kept in a small JSON file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub show_member_list: bool,
    pub desktop_notifications: bool,
    pub notification_sound: bool,
    pub send_typing: bool,
    /// Draw messages closer together, without avatars.
    pub compact: bool,
    pub locale: String,
    /// The official client build to report; `None` uses the built-in number.
    pub client_build_number: Option<u32>,
    /// The build the official client reported when last asked, and when
    /// that was, in seconds since 1970.
    pub detected_build_number: Option<u32>,
    pub detected_build_at: u64,
    pub last_guild: Option<u64>,
    pub last_channel: Option<u64>,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    /// How loud the microphone must be to transmit, in dB below full scale.
    pub input_sensitivity_db: f32,
    pub output_volume: f32,
    /// Whether the user left themselves muted or deafened.
    pub self_mute: bool,
    pub self_deaf: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_member_list: true,
            desktop_notifications: true,
            notification_sound: true,
            send_typing: true,
            compact: false,
            locale: "en-US".to_owned(),
            client_build_number: None,
            detected_build_number: None,
            detected_build_at: 0,
            last_guild: None,
            last_channel: None,
            input_device: None,
            output_device: None,
            input_sensitivity_db: rustcord_voice::conn::DEFAULT_THRESHOLD_DB,
            output_volume: 1.0,
            self_mute: false,
            self_deaf: false,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("rustcord").join("settings.json"))
}

impl Settings {
    pub fn voice_prefs(&self) -> VoicePrefs {
        VoicePrefs {
            input_device: self.input_device.clone(),
            output_device: self.output_device.clone(),
            output_volume: self.output_volume,
            threshold_db: self.input_sensitivity_db,
        }
    }

    pub fn load() -> Self {
        settings_path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Best effort: a preference that cannot be saved is not worth an error.
    pub fn save(&self) {
        let Some(path) = settings_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

/// The account token, kept in the operating system's credential store
/// (Keychain on macOS, Credential Manager on Windows, Secret Service on
/// Linux). It is never written to a plain file.
pub mod token {
    use super::{KEYRING_SERVICE, KEYRING_USER};

    fn entry() -> Option<keyring::Entry> {
        keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).ok()
    }

    pub fn load() -> Option<String> {
        entry()?
            .get_password()
            .ok()
            .filter(|token| !token.is_empty())
    }

    /// Returns whether the token was stored. When it was not, the user has
    /// to log in again next time.
    pub fn store(token: &str) -> bool {
        entry().is_some_and(|entry| entry.set_password(token).is_ok())
    }

    pub fn forget() {
        if let Some(entry) = entry() {
            let _ = entry.delete_credential();
        }
    }
}
