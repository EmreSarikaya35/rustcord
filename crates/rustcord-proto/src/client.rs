//! How this client describes itself to Discord.
//!
//! Discord's anti-abuse systems look at the client properties sent when
//! identifying and with every HTTP request. An account that shows up with an
//! unknown client is far more likely to be flagged, so rustcord presents the
//! same properties as the official web client running in a desktop browser.

use base64::Engine;
use serde::Serialize;

/// Build number of the official client these properties were modeled on.
/// Discord gates some behavior on a reasonably recent number.
pub const DEFAULT_BUILD_NUMBER: u32 = 478_231;

const CHROME_VERSION: &str = "154.0.0.0";

/// Gateway capabilities sent by the official client: lazy notes, versioned
/// read states and guild settings, deduplicated users, a prioritized READY,
/// protobuf settings, client state v2, passive guild updates v2, debounced
/// reactions and automatic call connect.
pub const CAPABILITIES: u32 = 1_734_653;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ClientProperties {
    pub os: String,
    pub browser: String,
    pub device: String,
    pub system_locale: String,
    pub has_client_mods: bool,
    pub browser_user_agent: String,
    pub browser_version: String,
    pub os_version: String,
    pub referrer: String,
    pub referring_domain: String,
    pub referrer_current: String,
    pub referring_domain_current: String,
    pub release_channel: String,
    pub client_build_number: u32,
    pub client_event_source: Option<String>,
    pub client_app_state: String,
}

impl ClientProperties {
    /// Properties of the web client in Chrome on the operating system this
    /// program was compiled for.
    pub fn web(build_number: u32, locale: &str) -> Self {
        let (os, os_version, platform) = match std::env::consts::OS {
            "macos" => ("Mac OS X", "10.15.7", "Macintosh; Intel Mac OS X 10_15_7"),
            "windows" => ("Windows", "10", "Windows NT 10.0; Win64; x64"),
            _ => ("Linux", "", "X11; Linux x86_64"),
        };
        Self {
            os: os.to_owned(),
            browser: "Chrome".to_owned(),
            device: String::new(),
            system_locale: locale.to_owned(),
            has_client_mods: false,
            browser_user_agent: format!(
                "Mozilla/5.0 ({platform}) AppleWebKit/537.36 (KHTML, like Gecko) \
                 Chrome/{CHROME_VERSION} Safari/537.36"
            ),
            browser_version: CHROME_VERSION.to_owned(),
            os_version: os_version.to_owned(),
            referrer: String::new(),
            referring_domain: String::new(),
            referrer_current: String::new(),
            referring_domain_current: String::new(),
            release_channel: "stable".to_owned(),
            client_build_number: build_number,
            client_event_source: None,
            client_app_state: "focused".to_owned(),
        }
    }

    /// The value of the `X-Super-Properties` HTTP header.
    pub fn super_properties(&self) -> String {
        let json = serde_json::to_vec(self).unwrap_or_default();
        base64::engine::general_purpose::STANDARD.encode(json)
    }
}

impl Default for ClientProperties {
    fn default() -> Self {
        Self::web(DEFAULT_BUILD_NUMBER, "en-US")
    }
}
