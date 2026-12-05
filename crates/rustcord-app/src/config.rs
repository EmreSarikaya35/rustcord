//! Where the app connects to, what it remembers between runs, and where the
//! account token is kept.

use std::path::PathBuf;

use rustcord_proto::gateway::conn::DEFAULT_GATEWAY_URL;
use rustcord_proto::rest::DEFAULT_BASE_URL;
use serde::{Deserialize, Serialize};

use crate::i18n::LangChoice;
use crate::keybinds::Keybinds;
use crate::theme::Palette;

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
    /// Where the QR code login is negotiated.
    pub remote_auth: String,
}

impl Endpoints {
    pub fn from_env() -> Self {
        let var = |name: &str, default: &str| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.is_empty())
                .filter(|value| {
                    let safe = is_safe_address(value);
                    if !safe {
                        crate::log::line(&format!(
                            "ignoring {name}: not encrypted and not on this machine"
                        ));
                    }
                    safe
                })
                .unwrap_or_else(|| default.to_owned())
        };
        Self {
            api: var("RUSTCORD_API_URL", DEFAULT_BASE_URL),
            gateway: var("RUSTCORD_GATEWAY_URL", DEFAULT_GATEWAY_URL),
            cdn: var("RUSTCORD_CDN_URL", DEFAULT_CDN_URL),
            remote_auth: var(
                "RUSTCORD_REMOTE_AUTH_URL",
                rustcord_proto::remote_auth::DEFAULT_REMOTE_AUTH_URL,
            ),
        }
    }

    /// Whether the app talks to something other than the real service. The
    /// stored token is neither read nor written then.
    pub fn is_custom(&self) -> bool {
        self.api != DEFAULT_BASE_URL
            || self.gateway != DEFAULT_GATEWAY_URL
            || self.cdn != DEFAULT_CDN_URL
            || self.remote_auth != rustcord_proto::remote_auth::DEFAULT_REMOTE_AUTH_URL
    }
}

/// Whether a server address may be used: encrypted, or on this machine.
/// Anything else could hand the login to whoever listens on the network.
pub fn is_safe_address(address: &str) -> bool {
    let Some((scheme, rest)) = address.split_once("://") else {
        return false;
    };
    match scheme {
        "https" | "wss" => !rest.is_empty(),
        "http" | "ws" => {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
            if authority.contains('@') {
                return false;
            }
            let host = match authority.strip_prefix('[') {
                Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
                None => authority.split(':').next().unwrap_or_default(),
            };
            matches!(host, "127.0.0.1" | "localhost" | "::1")
        }
        _ => false,
    }
}

/// How long a detected build number is trusted.
pub const BUILD_MAX_AGE_SECS: u64 = 24 * 60 * 60;
/// How long after a try, successful or not, the next one waits at least.
pub const BUILD_RETRY_SECS: u64 = 6 * 60 * 60;

/// An account the user logged in to, as the account switcher lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedAccount {
    pub id: u64,
    pub name: String,
    pub username: String,
    /// The hash of the avatar picture.
    pub avatar: Option<String>,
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
    /// When the build was last asked for, whether or not that worked.
    pub detect_build_tried_at: u64,
    pub last_guild: Option<u64>,
    pub last_channel: Option<u64>,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    /// How loud the microphone must be to transmit, in dB below full scale.
    pub input_sensitivity_db: f32,
    pub output_volume: f32,
    /// How much the microphone is amplified.
    pub input_volume: f32,
    /// Whether the user left themselves muted or deafened.
    pub self_mute: bool,
    pub self_deaf: bool,
    pub theme: Palette,
    /// The language of the interface: the system's unless one is chosen.
    pub language: LangChoice,
    /// The size of message text, in pixels.
    pub chat_font_size: u8,
    /// Times as 3:07 PM instead of 15:07.
    pub clock12: bool,
    /// Draw names in the color of the person's highest role.
    pub role_colors: bool,
    pub underline_links: bool,
    /// Show pictures and videos under the message that carries them.
    pub show_media: bool,
    /// Show previews of the links in a message.
    pub show_embeds: bool,
    pub show_reactions: bool,
    /// Show hidden text without a click.
    pub spoilers_always: bool,
    /// Put the text of the message in its notification.
    pub notification_preview: bool,
    /// Send the microphone only while the push to talk key is held.
    pub push_to_talk: bool,
    /// The most rows of a shared screen, and its pictures per second.
    pub screen_share_height: u16,
    pub screen_share_fps: u8,
    /// Offer to copy the ids of things.
    pub developer_mode: bool,
    /// Show things at once instead of fading them in.
    pub reduce_motion: bool,
    /// The accounts that can be switched to. Their tokens are in the
    /// system keychain, never here.
    pub accounts: Vec<SavedAccount>,
    /// The plugins that are switched on, by their settings key.
    pub plugins: std::collections::BTreeSet<String>,
    /// Play animated pictures instead of showing their first frame.
    pub play_gifs: bool,
    pub keybinds: Keybinds,
    /// Whether shortcuts work while another window is in front.
    pub global_keybinds: bool,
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
            detect_build_tried_at: 0,
            last_guild: None,
            last_channel: None,
            input_device: None,
            output_device: None,
            input_sensitivity_db: rustcord_voice::conn::DEFAULT_THRESHOLD_DB,
            output_volume: 1.0,
            input_volume: 1.0,
            self_mute: false,
            self_deaf: false,
            theme: Palette::Dark,
            language: LangChoice::Auto,
            chat_font_size: 16,
            clock12: false,
            role_colors: true,
            underline_links: false,
            show_media: true,
            show_embeds: true,
            show_reactions: true,
            spoilers_always: false,
            notification_preview: true,
            push_to_talk: false,
            screen_share_height: 720,
            screen_share_fps: 15,
            developer_mode: true,
            reduce_motion: false,
            accounts: Vec::new(),
            plugins: std::collections::BTreeSet::new(),
            play_gifs: true,
            keybinds: Keybinds::default(),
            global_keybinds: true,
        }
    }
}

/// The folder installed plugin scripts are kept in.
pub fn plugins_dir() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("rustcord").join("plugins"))
}

fn settings_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("rustcord").join("settings.json"))
}

impl Settings {
    /// Whether a built-in plugin is switched on.
    pub fn plugin(&self, plugin: crate::plugins::Builtin) -> bool {
        self.plugins.contains(plugin.key())
    }

    /// Whether to ask the official client for its build number now, given
    /// the time in seconds since 1970.
    pub fn should_detect_build(&self, now: u64) -> bool {
        if self.client_build_number.is_some() {
            return false;
        }
        if now.saturating_sub(self.detect_build_tried_at) < BUILD_RETRY_SECS {
            return false;
        }
        self.detected_build_number.is_none()
            || now.saturating_sub(self.detected_build_at) >= BUILD_MAX_AGE_SECS
    }

    pub fn voice_prefs(&self) -> VoicePrefs {
        VoicePrefs {
            input_device: self.input_device.clone(),
            output_device: self.output_device.clone(),
            output_volume: self.output_volume,
            input_volume: self.input_volume,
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

    /// The entry of one of several accounts, by its user id.
    fn entry_of(account: u64) -> Option<keyring::Entry> {
        keyring::Entry::new(KEYRING_SERVICE, &format!("{KEYRING_USER}:{account}")).ok()
    }

    pub fn load_for(account: u64) -> Option<String> {
        entry_of(account)?
            .get_password()
            .ok()
            .filter(|token| !token.is_empty())
    }

    pub fn store_for(account: u64, token: &str) -> bool {
        entry_of(account).is_some_and(|entry| entry.set_password(token).is_ok())
    }

    pub fn forget_for(account: u64) {
        if let Some(entry) = entry_of(account) {
            let _ = entry.delete_credential();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_accounts_are_kept_without_any_token() {
        let mut settings = Settings::default();
        settings.accounts.push(SavedAccount {
            id: 9,
            name: "Kaffin Alt".to_owned(),
            username: "kaffin.alt".to_owned(),
            avatar: None,
        });
        let text = serde_json::to_string(&settings).unwrap();
        assert!(!text.contains("token"));
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.accounts, settings.accounts);
        // Files written before accounts existed still load.
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.accounts.is_empty());
    }

    fn defaults() -> Endpoints {
        Endpoints {
            api: DEFAULT_BASE_URL.to_owned(),
            gateway: DEFAULT_GATEWAY_URL.to_owned(),
            cdn: DEFAULT_CDN_URL.to_owned(),
            remote_auth: rustcord_proto::remote_auth::DEFAULT_REMOTE_AUTH_URL.to_owned(),
        }
    }

    #[test]
    fn the_four_themes_are_read_by_name_and_dark_is_the_default() {
        for (name, palette) in [
            ("light", Palette::Light),
            ("ash", Palette::Ash),
            ("dark", Palette::Dark),
            ("onyx", Palette::Onyx),
            // What onyx was called in settings files written before.
            ("midnight", Palette::Onyx),
        ] {
            let settings: Settings =
                serde_json::from_str(&format!(r#"{{"theme": "{name}"}}"#)).unwrap();
            assert_eq!(settings.theme, palette);
        }
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.theme, Palette::Dark);
    }

    #[test]
    fn any_changed_address_counts_as_a_custom_server() {
        assert!(!defaults().is_custom());
        assert!(
            Endpoints {
                api: "http://127.0.0.1:1/api".to_owned(),
                ..defaults()
            }
            .is_custom()
        );
        assert!(
            Endpoints {
                gateway: "ws://127.0.0.1:1".to_owned(),
                ..defaults()
            }
            .is_custom()
        );
        assert!(
            Endpoints {
                cdn: "http://127.0.0.1:1/cdn".to_owned(),
                ..defaults()
            }
            .is_custom()
        );
    }

    #[test]
    fn unencrypted_addresses_are_only_accepted_on_this_machine() {
        assert!(is_safe_address("https://example.com/api"));
        assert!(is_safe_address("wss://gateway.example.com"));
        assert!(is_safe_address("http://127.0.0.1:4100/api/v9"));
        assert!(is_safe_address("ws://localhost:4100"));
        assert!(is_safe_address("ws://[::1]:4100"));
        assert!(!is_safe_address("ws://example.com"));
        assert!(!is_safe_address("http://127.0.0.1.example.com/api"));
        assert!(!is_safe_address("http://localhost@example.com/"));
        assert!(!is_safe_address("ftp://127.0.0.1"));
        assert!(!is_safe_address(""));
    }

    #[test]
    fn the_build_number_is_not_looked_up_again_right_after_a_try() {
        let mut settings = Settings::default();
        let now = 1_000_000;
        assert!(settings.should_detect_build(now));
        // A failed try is remembered for a while.
        settings.detect_build_tried_at = now;
        assert!(!settings.should_detect_build(now + 60));
        assert!(settings.should_detect_build(now + BUILD_RETRY_SECS));
        // A fresh success is trusted for a day.
        settings.detected_build_number = Some(5);
        settings.detected_build_at = now;
        settings.detect_build_tried_at = now;
        assert!(!settings.should_detect_build(now + BUILD_RETRY_SECS));
        assert!(settings.should_detect_build(now + BUILD_MAX_AGE_SECS));
        // A number set by hand is never second-guessed.
        settings.client_build_number = Some(9);
        assert!(!settings.should_detect_build(now + 10 * BUILD_MAX_AGE_SECS));
    }
}
