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
    /// Play a sound when muting, deafening, joining or leaving a call, and
    /// while a call rings.
    pub sounds: bool,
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
    /// How loud single people are played in calls, by user id; 1.0 when
    /// not named.
    pub user_volumes: std::collections::BTreeMap<u64, f32>,
    /// Whether background noise is taken out of the microphone.
    pub noise_suppression: bool,
    /// People the user silenced for themselves in calls.
    pub muted_users: Vec<u64>,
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
    /// token store, never here.
    pub accounts: Vec<SavedAccount>,
    /// The plugins that are switched on, by their settings key.
    pub plugins: std::collections::BTreeSet<String>,
    /// Play animated pictures instead of showing their first frame.
    pub play_gifs: bool,
    pub keybinds: Keybinds,
    /// Whether shortcuts work while another window is in front.
    pub global_keybinds: bool,
    /// Look for a newer build while the app runs.
    pub check_for_updates: bool,
    /// Save a new order of the server bar in the Discord account, so that
    /// the official apps show it too.
    pub sync_guild_order: bool,
    /// The order of the server bar kept on this computer, by account id:
    /// used when it is not saved in the account, or could not be.
    pub guild_orders: std::collections::BTreeMap<String, Vec<SavedFolder>>,
    /// Show the song playing on this computer as "Listening to".
    pub share_listening: bool,
    /// The players looked at for it.
    pub listen_apple_music: bool,
    pub listen_youtube_music: bool,
}

/// One place of the server bar as kept on this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedFolder {
    /// `None` for a server that stands alone.
    pub id: Option<i64>,
    pub name: Option<String>,
    pub color: Option<u64>,
    pub guilds: Vec<u64>,
}

impl SavedFolder {
    pub fn from_folders(folders: &[rustcord_proto::folders::GuildFolder]) -> Vec<Self> {
        folders
            .iter()
            .map(|folder| Self {
                id: folder.id,
                name: folder.name.clone(),
                color: folder.color,
                guilds: folder.guild_ids.iter().map(|id| id.0).collect(),
            })
            .collect()
    }

    pub fn to_folders(saved: &[Self]) -> Vec<rustcord_proto::folders::GuildFolder> {
        use rustcord_proto::Id;
        use rustcord_proto::folders::GuildFolder;
        saved
            .iter()
            .flat_map(|folder| {
                let ids = folder.guilds.iter().copied().map(Id);
                match folder.id {
                    Some(id) => vec![GuildFolder::folder(
                        id,
                        folder.name.clone(),
                        folder.color,
                        ids.collect(),
                    )],
                    None => ids.map(GuildFolder::single).collect(),
                }
            })
            .collect()
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_member_list: true,
            desktop_notifications: true,
            notification_sound: true,
            sounds: true,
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
            user_volumes: std::collections::BTreeMap::new(),
            muted_users: Vec::new(),
            noise_suppression: true,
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
            check_for_updates: true,
            sync_guild_order: true,
            guild_orders: std::collections::BTreeMap::new(),
            share_listening: true,
            listen_apple_music: true,
            listen_youtube_music: true,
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
    /// The players to read the song from; none when sharing is off.
    pub fn listening_sources(&self) -> crate::nowplaying::Wanted {
        crate::nowplaying::Wanted {
            apple_music: self.share_listening && self.listen_apple_music,
            youtube_music: self.share_listening && self.listen_youtube_music,
        }
    }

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
            user_gains: self.user_gains(),
            noise_suppression: self.noise_suppression,
        }
    }

    /// How loud a person is played in calls: 0.0 when silenced.
    pub fn user_gain(&self, user: u64) -> f32 {
        if self.muted_users.contains(&user) {
            0.0
        } else {
            self.user_volumes.get(&user).copied().unwrap_or(1.0)
        }
    }

    /// Everyone who is not played as received, with how loud they are.
    pub fn user_gains(&self) -> std::collections::HashMap<u64, f32> {
        let users = self.user_volumes.keys().chain(&self.muted_users);
        users.map(|user| (*user, self.user_gain(*user))).collect()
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

/// The account tokens. On Windows and Linux they are kept in the operating
/// system's credential store (Credential Manager, Secret Service). On macOS
/// they are kept in a file only the user can read: the app is not signed
/// with a Developer ID, so the Keychain would ask for the password again on
/// every launch.
pub mod token {
    use super::{KEYRING_SERVICE, KEYRING_USER};

    pub fn load() -> Option<String> {
        load_key(KEYRING_USER)
    }

    /// Returns whether the token was stored. When it was not, the user has
    /// to log in again next time.
    pub fn store(token: &str) -> bool {
        store_key(KEYRING_USER, token)
    }

    pub fn forget() {
        forget_key(KEYRING_USER);
    }

    pub fn load_for(account: u64) -> Option<String> {
        load_key(&key_of(account))
    }

    pub fn store_for(account: u64, token: &str) -> bool {
        store_key(&key_of(account), token)
    }

    pub fn forget_for(account: u64) {
        forget_key(&key_of(account));
    }

    /// The name of one of several accounts' tokens, by its user id.
    fn key_of(account: u64) -> String {
        format!("{KEYRING_USER}:{account}")
    }

    fn load_key(key: &str) -> Option<String> {
        if !cfg!(target_os = "macos") {
            return keychain::load(key);
        }
        let path = file::path()?;
        if let Some(known) = file::get(&path, key) {
            return Some(known).filter(|token| !token.is_empty());
        }
        // A token saved by a version that used the Keychain: moved over the
        // first time, which is the last time macOS asks about it.
        let old = keychain::load(key);
        if file::set(&path, key, old.as_deref().unwrap_or_default()) && old.is_some() {
            keychain::forget(key);
        }
        old
    }

    fn store_key(key: &str, token: &str) -> bool {
        if !cfg!(target_os = "macos") {
            return keychain::store(key, token);
        }
        file::path().is_some_and(|path| file::set(&path, key, token))
    }

    fn forget_key(key: &str) {
        if !cfg!(target_os = "macos") {
            return keychain::forget(key);
        }
        // Kept as an empty entry, so the Keychain is not asked again.
        if let Some(path) = file::path() {
            file::set(&path, key, "");
        }
    }

    mod keychain {
        use super::KEYRING_SERVICE;

        fn entry(key: &str) -> Option<keyring::Entry> {
            keyring::Entry::new(KEYRING_SERVICE, key).ok()
        }

        pub fn load(key: &str) -> Option<String> {
            entry(key)?
                .get_password()
                .ok()
                .filter(|token| !token.is_empty())
        }

        pub fn store(key: &str, token: &str) -> bool {
            entry(key).is_some_and(|entry| entry.set_password(token).is_ok())
        }

        pub fn forget(key: &str) {
            if let Some(entry) = entry(key) {
                let _ = entry.delete_credential();
            }
        }
    }

    /// Tokens by name in one JSON file that only the user may read. An empty
    /// token means there is none, and that this has been looked into.
    pub(super) mod file {
        use std::collections::BTreeMap;
        use std::io::Write;
        use std::path::{Path, PathBuf};

        pub fn path() -> Option<PathBuf> {
            Some(dirs::config_dir()?.join("rustcord").join("tokens.json"))
        }

        fn read(path: &Path) -> BTreeMap<String, String> {
            std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default()
        }

        pub fn get(path: &Path, key: &str) -> Option<String> {
            read(path).remove(key)
        }

        /// Returns whether the file was written.
        pub fn set(path: &Path, key: &str, token: &str) -> bool {
            let mut tokens = read(path);
            tokens.insert(key.to_owned(), token.to_owned());
            let Ok(json) = serde_json::to_vec(&tokens) else {
                return false;
            };
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            // Written beside the file and moved over it, so a crash cannot
            // leave half a file, and never readable by anyone else.
            let draft = path.with_extension("json.new");
            let _ = std::fs::remove_file(&draft);
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let written = options
                .open(&draft)
                .and_then(|mut file| file.write_all(&json).and_then(|()| file.sync_all()))
                .and_then(|()| std::fs::rename(&draft, path));
            if written.is_err() {
                let _ = std::fs::remove_file(&draft);
            }
            written.is_ok()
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

    #[test]
    fn token_file_keeps_tokens_by_name_for_the_user_only() {
        let dir = std::env::temp_dir().join(format!("rustcord-tokens-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("tokens.json");
        // Nothing is known about a token that was never looked into.
        assert_eq!(token::file::get(&path, "token"), None);
        assert!(token::file::set(&path, "token", "first"));
        assert!(token::file::set(&path, "token:9", "second"));
        assert!(token::file::set(&path, "token", "changed"));
        assert_eq!(token::file::get(&path, "token").as_deref(), Some("changed"));
        assert_eq!(
            token::file::get(&path, "token:9").as_deref(),
            Some("second")
        );
        // A forgotten token stays known, as an empty one.
        assert!(token::file::set(&path, "token:9", ""));
        assert_eq!(token::file::get(&path, "token:9").as_deref(), Some(""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(!dir.join("tokens.json.new").exists());
        let _ = std::fs::remove_dir_all(&dir);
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
