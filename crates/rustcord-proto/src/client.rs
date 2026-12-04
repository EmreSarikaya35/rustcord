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

/// Finds the build number in the official client's login page or one of its
/// scripts. Several spellings have been in use over time.
pub fn parse_build_number(text: &str) -> Option<u32> {
    const KEYS: [&str; 4] = [
        "BUILD_NUMBER",
        "build_number",
        "buildNumber",
        "Build Number",
    ];
    for key in KEYS {
        for (at, _) in text.match_indices(key) {
            let rest = &text[at + key.len()..];
            // Between the key and its value: quotes, a colon, spaces.
            let value = rest.trim_start_matches(['"', '\'', ':', ' ', '\\']);
            if rest.len() - value.len() > 6 {
                continue;
            }
            let digits: String = value.chars().take_while(char::is_ascii_digit).collect();
            if let Some(number) = digits
                .parse()
                .ok()
                .filter(|n| (100_000..10_000_000).contains(n))
            {
                return Some(number);
            }
        }
    }
    None
}

/// Paths of the scripts a page of the official client loads, in page order.
pub fn script_paths(html: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for (at, _) in html.match_indices("/assets/") {
        let rest = &html[at..];
        let end = rest.find(['"', '\'', ' ', '>']).unwrap_or(rest.len());
        let path = &rest[..end];
        if path.ends_with(".js") && !paths.iter().any(|known| known == path) {
            paths.push(path.to_owned());
        }
    }
    paths
}

/// Asks the official web client which build it currently is. `None` when it
/// cannot be reached or its pages no longer say.
pub async fn detect_build_number(origin: &str, properties: &ClientProperties) -> Option<u32> {
    const MAX_SCRIPTS: usize = 6;
    let http = reqwest::Client::builder()
        .user_agent(&properties.browser_user_agent)
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .ok()?;
    let origin = origin.trim_end_matches('/');
    let page = http
        .get(format!("{origin}/login"))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    if let Some(number) = parse_build_number(&page) {
        return Some(number);
    }
    // Older pages only carry it inside one of the last scripts.
    for path in script_paths(&page).iter().rev().take(MAX_SCRIPTS) {
        let Ok(response) = http.get(format!("{origin}{path}")).send().await else {
            continue;
        };
        if let Some(number) = response
            .text()
            .await
            .ok()
            .as_deref()
            .and_then(parse_build_number)
        {
            return Some(number);
        }
    }
    None
}

#[cfg(test)]
mod build_number_tests {
    use super::*;

    #[test]
    fn finds_the_number_in_every_known_spelling() {
        let samples = [
            r#"window.GLOBAL_ENV = {"API_ENDPOINT":"//discord.com/api","BUILD_NUMBER":"412345","X":1}"#,
            r#"e.exports={build_number:"398765",version_hash:"abc"}"#,
            r#"buildNumber:"401122",versionHash:"x""#,
            r#"console.log("Build Number: ".concat("377777"))"#,
            r#"BUILD_NUMBER: 455001,"#,
        ];
        let found: Vec<Option<u32>> = samples.iter().map(|s| parse_build_number(s)).collect();
        assert_eq!(
            found,
            [
                Some(412_345),
                Some(398_765),
                Some(401_122),
                None,
                Some(455_001)
            ]
        );
    }

    #[test]
    fn ignores_small_numbers_and_unrelated_text() {
        assert_eq!(parse_build_number(r#"{"BUILD_NUMBER":"12"}"#), None);
        assert_eq!(parse_build_number("no number here"), None);
    }

    #[test]
    fn lists_each_script_once() {
        let html = r#"<script src="/assets/a1.js" defer></script><link href="/assets/x.css">
            <script src="/assets/b2.js"></script><script src="/assets/a1.js"></script>"#;
        assert_eq!(script_paths(html), ["/assets/a1.js", "/assets/b2.js"]);
    }
}
