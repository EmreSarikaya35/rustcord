use std::fmt;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};

use crate::Id;
use crate::client::ClientProperties;
use crate::model::{Channel, Emoji, Message, User};
use crate::rest::RestError;
use crate::rest::ratelimit::{Blocked, Limiter, number, seconds};

/// How many times a rate-limited request is retried before giving up.
const MAX_RETRIES: u32 = 3;

/// Longest rate limit the client waits out itself. Anything longer is
/// reported to the caller instead of silently hanging.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);

/// Added to every wait the API asks for, so that a retry never arrives a
/// moment too early.
const RETRY_MARGIN: Duration = Duration::from_millis(250);

/// How long everything stops after a 429 that says nothing about when to
/// come back. Those come from Discord's edge, not from the API.
const EDGE_BLOCK_WAIT: Duration = Duration::from_secs(120);

/// Most channels one bulk read receipt may name.
pub const MAX_BULK_ACK: usize = 100;

/// Most messages the API returns per page.
const MAX_PAGE_SIZE: u8 = 100;

/// An account of another service linked to the user's own.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct Connection {
    /// The service: `spotify`, `steam`, `github`, …
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub verified: bool,
    /// 1 when shown on the profile, 0 when hidden.
    pub visibility: u8,
}

/// A game of a profile's "Favorite Games" board.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Game {
    pub id: Id,
    pub name: String,
    /// The address of its cover, used as given.
    pub cover: Option<String>,
    /// The hash of the application icon, shown when there is no cover.
    pub icon: Option<String>,
}

/// An emblem on a profile.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct Badge {
    pub id: String,
    pub description: String,
    /// The hash of its picture under `badge-icons`.
    pub icon: String,
}

/// What a profile card shows beyond the user itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    /// Whose profile this is.
    pub user: Id,
    /// Small emblems beside the name: Nitro, account age and the like.
    pub badges: Vec<Badge>,
    /// The servers the user shares with whoever asked.
    pub mutual_guilds: Vec<Id>,
    /// The games of the "Favorite Games" board, in its order.
    pub games: Vec<Id>,
    pub bio: String,
    pub pronouns: String,
    /// The hash of the banner picture.
    pub banner: Option<String>,
    /// The banner color chosen by the user, as 0xRRGGBB.
    pub accent: Option<u32>,
}

pub struct Client {
    http: reqwest::Client,
    /// For the CDN and other hosts that must not see the token.
    plain: reqwest::Client,
    base_url: String,
    limiter: Limiter,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// A message to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateMessage {
    pub content: String,
    /// Echoed back on the gateway so the confirmed message can be matched with
    /// the one shown optimistically.
    pub nonce: Option<String>,
    pub reply_to: Option<Id>,
    pub attachments: Vec<Upload>,
    /// Stickers sent with the message, at most three.
    pub stickers: Vec<Id>,
    /// With `reply_to`: do not notify the author of the message replied to.
    pub silent_reply: bool,
    /// Forward this message (its channel, its id) instead of writing one.
    pub forward: Option<(Id, Id)>,
}

/// A file to attach to a message.
#[derive(Clone, PartialEq, Eq)]
pub struct Upload {
    pub filename: String,
    pub bytes: Vec<u8>,
}

impl fmt::Debug for Upload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Upload({}, {} bytes)", self.filename, self.bytes.len())
    }
}

/// The outcome of a password login.
#[derive(Clone, PartialEq, Eq)]
pub enum Login {
    Token(String),
    /// A second factor is required; pass the ticket to [`login_totp`].
    MfaRequired {
        ticket: String,
    },
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Token(_) => "Login::Token(<redacted>)",
            Self::MfaRequired { .. } => "Login::MfaRequired",
        })
    }
}

/// Someone banned from a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ban {
    pub user: User,
    pub reason: Option<String>,
}

/// One line of a server's audit log: who did what to whom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    /// Also tells when it happened.
    pub id: Id,
    pub user: Option<User>,
    /// Discord's number for what was done, such as 22 for a ban.
    pub action: u16,
    pub target_id: Option<Id>,
    /// The target, when it is a user the log knows.
    pub target_user: Option<User>,
    pub reason: Option<String>,
}

/// An animated picture offered by the GIF picker.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct Gif {
    pub title: String,
    /// The page of the picture; sending it as a message shows the picture.
    pub url: String,
    /// The animation itself, in the format that was asked for.
    pub src: String,
    /// A still-capable picture of it.
    pub gif_src: String,
    pub width: u32,
    pub height: u32,
}

impl Gif {
    /// The address to draw in the picker.
    pub fn picture(&self) -> &str {
        if self.gif_src.is_empty() {
            &self.src
        } else {
            &self.gif_src
        }
    }
}

/// A search the GIF picker suggests, with a picture for its tile.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct GifCategory {
    pub name: String,
    pub src: String,
}

/// What the GIF picker shows before anything is typed.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct GifTrending {
    pub categories: Vec<GifCategory>,
    pub gifs: Vec<Gif>,
}

/// One of Discord's own sticker packs.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct StickerPack {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub stickers: Vec<crate::model::Sticker>,
}

/// What a search asks for: words and the filters around them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchFilters {
    pub content: String,
    /// Written by any of these people.
    pub authors: Vec<Id>,
    /// Mentioning any of these people.
    pub mentions: Vec<Id>,
    /// In these channels of the server.
    pub channels: Vec<Id>,
    /// Carrying these kinds of content: `link`, `embed`, `file`, …
    pub has: Vec<String>,
}

/// One page of search results.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchPage {
    pub total: u32,
    pub messages: Vec<Message>,
}

fn base_headers(properties: &ClientProperties) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let mut put = |name: &'static str, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    };
    put("x-super-properties", &properties.super_properties());
    put("x-discord-locale", &properties.system_locale);
    put(
        "accept-language",
        &format!("{},en;q=0.9", properties.system_locale),
    );
    put("origin", "https://discord.com");
    put("referer", "https://discord.com/channels/@me");
    headers
}

fn http_client(
    properties: &ClientProperties,
    headers: HeaderMap,
) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .default_headers(headers)
        .user_agent(&properties.browser_user_agent)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()
}

async fn login_request(
    base_url: &str,
    properties: &ClientProperties,
    path: &str,
    body: Value,
) -> Result<Login, RestError> {
    let http = http_client(properties, base_headers(properties))?;
    let url = format!("{}{path}", base_url.trim_end_matches('/'));
    let response = http.post(url).json(&body).send().await?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if let Some(token) = body.get("token").and_then(Value::as_str) {
        return Ok(Login::Token(token.to_owned()));
    }
    if let Some(ticket) = body.get("ticket").and_then(Value::as_str) {
        return Ok(Login::MfaRequired {
            ticket: ticket.to_owned(),
        });
    }
    Err(if body.get("captcha_key").is_some() {
        RestError::CaptchaRequired
    } else if status == StatusCode::TOO_MANY_REQUESTS {
        RestError::RateLimited {
            retry_after: seconds(body["retry_after"].as_f64().unwrap_or(1.0)),
        }
    } else if status.is_client_error() {
        RestError::Unauthorized
    } else {
        RestError::Http(status.as_u16())
    })
}

/// Logs in with an email address (or phone number) and password.
pub async fn login(
    base_url: &str,
    properties: &ClientProperties,
    login: &str,
    password: &str,
) -> Result<Login, RestError> {
    let body = json!({
        "login": login,
        "password": password,
        "undelete": false,
        "login_source": null,
        "gift_code_sku_id": null,
    });
    login_request(base_url, properties, "/auth/login", body).await
}

/// Completes a login with a code from an authenticator app.
pub async fn login_totp(
    base_url: &str,
    properties: &ClientProperties,
    ticket: &str,
    code: &str,
) -> Result<Login, RestError> {
    let body =
        json!({"code": code, "ticket": ticket, "login_source": null, "gift_code_sku_id": null});
    login_request(base_url, properties, "/auth/mfa/totp", body).await
}

/// Trades the ticket of a QR code login for the token, which comes back
/// encrypted to the key the code was made from.
pub async fn remote_auth_login(
    base_url: &str,
    properties: &ClientProperties,
    ticket: &str,
) -> Result<String, RestError> {
    let http = http_client(properties, base_headers(properties))?;
    let url = format!(
        "{}/users/@me/remote-auth/login",
        base_url.trim_end_matches('/')
    );
    let response = http
        .post(url)
        .json(&json!({"ticket": ticket}))
        .send()
        .await?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if let Some(sealed) = body.get("encrypted_token").and_then(Value::as_str) {
        return Ok(sealed.to_owned());
    }
    Err(if body.get("captcha_key").is_some() {
        RestError::CaptchaRequired
    } else {
        RestError::Http(status.as_u16())
    })
}

/// Percent-encodes one path segment.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// How an emoji is spelled in a reaction route.
fn reaction_segment(emoji: &Emoji) -> String {
    let name = emoji.name.as_deref().unwrap_or("");
    match emoji.id {
        Some(id) => encode(&format!("{name}:{id}")),
        None => encode(name),
    }
}

impl Client {
    pub fn new(token: &str, base_url: &str) -> Result<Self, RestError> {
        Self::with_properties(token, base_url, &ClientProperties::default(), None)
    }

    /// `timezone` is an IANA name such as `Europe/Istanbul`.
    pub fn with_properties(
        token: &str,
        base_url: &str,
        properties: &ClientProperties,
        timezone: Option<&str>,
    ) -> Result<Self, RestError> {
        let mut authorization =
            HeaderValue::from_str(token).map_err(|_| RestError::InvalidToken)?;
        authorization.set_sensitive(true);
        let mut headers = base_headers(properties);
        headers.insert(AUTHORIZATION, authorization);
        if let Some(timezone) = timezone.and_then(|tz| HeaderValue::from_str(tz).ok()) {
            headers.insert("x-discord-timezone", timezone);
        }
        Ok(Self {
            http: http_client(properties, headers)?,
            plain: http_client(properties, HeaderMap::new())?,
            base_url: base_url.trim_end_matches('/').to_owned(),
            limiter: Limiter::default(),
        })
    }

    /// Downloads a file from the CDN or any other URL, without credentials.
    /// Fails for bodies larger than `max_bytes`.
    pub async fn download(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>, RestError> {
        let mut response = self.plain.get(url).send().await?;
        if !response.status().is_success() {
            return Err(RestError::Http(response.status().as_u16()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > max_bytes {
                return Err(RestError::Decode("file too large".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    async fn call(
        &self,
        method: Method,
        route: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Response, RestError> {
        self.execute(route, || {
            let request = self.request(method.clone(), path);
            match body {
                Some(body) => request.json(body),
                None => request,
            }
        })
        .await
    }

    async fn messages_from(response: Response) -> Result<Vec<Message>, RestError> {
        match response.json::<Value>().await? {
            Value::Array(items) => Ok(items
                .into_iter()
                .filter_map(|item| serde_json::from_value(item).ok())
                .collect()),
            _ => Err(RestError::Decode("expected an array of messages".into())),
        }
    }

    /// Fetches the messages surrounding `around`, newest first.
    pub async fn get_messages_around(
        &self,
        channel: Id,
        around: Id,
        limit: u8,
    ) -> Result<Vec<Message>, RestError> {
        let route = format!("GET /channels/{channel}/messages");
        let path = format!("/channels/{channel}/messages?around={around}&limit={limit}");
        Self::messages_from(self.call(Method::GET, &route, &path, None).await?).await
    }

    pub async fn get_pins(&self, channel: Id) -> Result<Vec<Message>, RestError> {
        let route = format!("GET /channels/{channel}/pins");
        let path = format!("/channels/{channel}/pins");
        Self::messages_from(self.call(Method::GET, &route, &path, None).await?).await
    }

    /// The suggested searches and popular pictures of the GIF picker.
    pub async fn gifs_trending(&self, locale: &str) -> Result<GifTrending, RestError> {
        let path = format!("/gifs/trending?locale={}&media_format=webm", encode(locale));
        Ok(self
            .call(Method::GET, "GET /gifs/trending", &path, None)
            .await?
            .json()
            .await?)
    }

    /// Animated pictures matching a search.
    pub async fn gifs_search(&self, query: &str, locale: &str) -> Result<Vec<Gif>, RestError> {
        let path = format!(
            "/gifs/search?q={}&media_format=webm&locale={}",
            encode(query),
            encode(locale)
        );
        let mut body: Value = self
            .call(Method::GET, "GET /gifs/search", &path, None)
            .await?
            .json()
            .await?;
        // A bare list, or one wrapped like the trending page.
        let list = if body.is_array() {
            body
        } else {
            body["gifs"].take()
        };
        Ok(serde_json::from_value(list).unwrap_or_default())
    }

    /// Discord's own sticker packs.
    pub async fn sticker_packs(&self, locale: &str) -> Result<Vec<StickerPack>, RestError> {
        #[derive(serde::Deserialize)]
        struct Packs {
            #[serde(default)]
            sticker_packs: Vec<StickerPack>,
        }
        let path = format!("/sticker-packs?locale={}", encode(locale));
        let packs: Packs = self
            .call(Method::GET, "GET /sticker-packs", &path, None)
            .await?
            .json()
            .await?;
        Ok(packs.sticker_packs)
    }

    /// The newest messages that mention the user, in every server.
    pub async fn get_mentions(&self) -> Result<Vec<Message>, RestError> {
        let path = "/users/@me/mentions?limit=25&roles=true&everyone=true";
        Self::messages_from(
            self.call(Method::GET, "GET /users/@me/mentions", path, None)
                .await?,
        )
        .await
    }

    pub async fn set_pinned(
        &self,
        channel: Id,
        message: Id,
        pinned: bool,
    ) -> Result<(), RestError> {
        let route = format!("PUT /channels/{channel}/pins/:id");
        let path = format!("/channels/{channel}/pins/{message}");
        let method = if pinned { Method::PUT } else { Method::DELETE };
        self.call(method, &route, &path, None).await.map(drop)
    }

    /// Shows the user as typing for the next ten seconds.
    pub async fn trigger_typing(&self, channel: Id) -> Result<(), RestError> {
        let route = format!("POST /channels/{channel}/typing");
        let path = format!("/channels/{channel}/typing");
        self.call(Method::POST, &route, &path, None).await.map(drop)
    }

    pub async fn add_reaction(
        &self,
        channel: Id,
        message: Id,
        emoji: &Emoji,
    ) -> Result<(), RestError> {
        let route = format!("PUT /channels/{channel}/messages/:id/reactions");
        let path = format!(
            "/channels/{channel}/messages/{message}/reactions/{}/@me?location=Message&type=0",
            reaction_segment(emoji)
        );
        self.call(Method::PUT, &route, &path, None).await.map(drop)
    }

    pub async fn remove_reaction(
        &self,
        channel: Id,
        message: Id,
        emoji: &Emoji,
    ) -> Result<(), RestError> {
        let route = format!("DELETE /channels/{channel}/messages/:id/reactions");
        let path = format!(
            "/channels/{channel}/messages/{message}/reactions/{}/0/@me?location=Message&burst=false",
            reaction_segment(emoji)
        );
        self.call(Method::DELETE, &route, &path, None)
            .await
            .map(drop)
    }

    /// Opens (or returns the existing) DM with a user.
    pub async fn create_dm(&self, user: Id) -> Result<Channel, RestError> {
        let body = json!({"recipients": [user]});
        let response = self
            .call(
                Method::POST,
                "POST /users/@me/channels",
                "/users/@me/channels",
                Some(&body),
            )
            .await?;
        Ok(response.json().await?)
    }

    /// Starts a group conversation with these people.
    pub async fn create_group(&self, users: &[Id]) -> Result<Channel, RestError> {
        let body = json!({"recipients": users});
        let response = self
            .call(
                Method::POST,
                "POST /users/@me/channels",
                "/users/@me/channels",
                Some(&body),
            )
            .await?;
        Ok(response.json().await?)
    }

    /// Closes a direct conversation, or leaves a group.
    pub async fn close_dm(&self, channel: Id) -> Result<(), RestError> {
        let path = format!("/channels/{channel}?silent=false");
        self.call(Method::DELETE, "DELETE /channels/:id", &path, None)
            .await
            .map(drop)
    }

    /// Adds someone to a group conversation.
    pub async fn add_recipient(&self, channel: Id, user: Id) -> Result<(), RestError> {
        let path = format!("/channels/{channel}/recipients/{user}");
        self.call(
            Method::PUT,
            "PUT /channels/:id/recipients/:id",
            &path,
            Some(&json!({})),
        )
        .await
        .map(drop)
    }

    /// Renames a group conversation; an empty name removes it.
    pub async fn rename_group(&self, channel: Id, name: &str) -> Result<(), RestError> {
        let path = format!("/channels/{channel}");
        let body = json!({"name": if name.is_empty() { Value::Null } else { json!(name) }});
        self.call(Method::PATCH, "PATCH /channels/:id", &path, Some(&body))
            .await
            .map(drop)
    }

    /// The private note kept about a user; empty when there is none.
    pub async fn get_note(&self, user: Id) -> Result<String, RestError> {
        let path = format!("/users/@me/notes/{user}");
        match self
            .call(Method::GET, "GET /users/@me/notes/:id", &path, None)
            .await
        {
            Ok(response) => {
                let body: Value = response.json().await?;
                Ok(body["note"].as_str().unwrap_or_default().to_owned())
            }
            Err(RestError::NotFound) => Ok(String::new()),
            Err(error) => Err(error),
        }
    }

    /// Saves the private note about a user; an empty one removes it.
    pub async fn set_note(&self, user: Id, note: &str) -> Result<(), RestError> {
        let path = format!("/users/@me/notes/{user}");
        self.call(
            Method::PUT,
            "PUT /users/@me/notes/:id",
            &path,
            Some(&json!({"note": note})),
        )
        .await
        .map(drop)
    }

    /// Saves the account's status and custom status. Only that part of the
    /// settings is sent, so nothing else changes.
    pub async fn set_status_settings(
        &self,
        status: &crate::status::StatusSettings,
    ) -> Result<(), RestError> {
        let body = json!({"settings": status.to_settings_proto()});
        self.call(
            Method::PATCH,
            "PATCH /users/@me/settings-proto/1",
            "/users/@me/settings-proto/1",
            Some(&body),
        )
        .await
        .map(drop)
    }

    /// Searches a server (`guild`) or a private channel for messages.
    pub async fn search(
        &self,
        guild: Option<Id>,
        channel: Option<Id>,
        filters: &SearchFilters,
        offset: u32,
    ) -> Result<SearchPage, RestError> {
        let base = match (guild, channel) {
            (Some(guild), _) => format!("/guilds/{guild}/messages/search"),
            (None, Some(channel)) => format!("/channels/{channel}/messages/search"),
            (None, None) => return Ok(SearchPage::default()),
        };
        let mut parts = Vec::new();
        if !filters.content.is_empty() {
            parts.push(format!("content={}", encode(&filters.content)));
        }
        parts.extend(filters.authors.iter().map(|id| format!("author_id={id}")));
        parts.extend(filters.mentions.iter().map(|id| format!("mentions={id}")));
        parts.extend(filters.has.iter().map(|has| format!("has={}", encode(has))));
        if guild.is_some() {
            parts.extend(filters.channels.iter().map(|id| format!("channel_id={id}")));
            if let Some(channel) = channel.filter(|_| filters.channels.is_empty()) {
                parts.push(format!("channel_id={channel}"));
            }
        }
        parts.push(format!("offset={offset}"));
        let path = format!("{base}?{}", parts.join("&"));
        let route = format!("GET {base}");
        let mut body: Value = self
            .call(Method::GET, &route, &path, None)
            .await?
            .json()
            .await?;
        let total = body["total_results"].as_u64().unwrap_or(0) as u32;
        // Each hit is an array of context messages; the hit itself comes first.
        let messages = match body["messages"].take() {
            Value::Array(groups) => groups
                .into_iter()
                .filter_map(|mut group| match group.get_mut(0).map(Value::take) {
                    Some(hit) => serde_json::from_value(hit).ok(),
                    None => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        Ok(SearchPage { total, messages })
    }

    /// Sends, accepts (`PUT`) or removes a friend request or friendship.
    pub async fn set_relationship(&self, user: Id, friend: bool) -> Result<(), RestError> {
        let path = format!("/users/@me/relationships/{user}");
        let (method, body) = if friend {
            (Method::PUT, Some(json!({})))
        } else {
            (Method::DELETE, None)
        };
        self.call(method, "/users/@me/relationships/:id", &path, body.as_ref())
            .await
            .map(drop)
    }

    /// Blocks a user: no messages or friend requests from them any more.
    pub async fn block(&self, user: Id) -> Result<(), RestError> {
        let path = format!("/users/@me/relationships/{user}");
        let body = json!({"type": 2});
        self.call(
            Method::PUT,
            "/users/@me/relationships/:id",
            &path,
            Some(&body),
        )
        .await
        .map(drop)
    }

    /// Sends a friend request to a username.
    pub async fn add_friend(&self, username: &str) -> Result<(), RestError> {
        let body = json!({"username": username});
        self.call(
            Method::POST,
            "POST /users/@me/relationships",
            "/users/@me/relationships",
            Some(&body),
        )
        .await
        .map(drop)
    }

    /// Creates a server from Discord's default template: a text and a voice
    /// channel. It arrives over the gateway like any server one joins.
    pub async fn create_guild(&self, name: &str) -> Result<(), RestError> {
        let body = json!({
            "name": name,
            "icon": null,
            "channels": [],
            "system_channel_id": null,
            "guild_template_code": "2TffvPucqHkN",
        });
        self.call(Method::POST, "POST /guilds", "/guilds", Some(&body))
            .await
            .map(drop)
    }

    /// Leaves a server.
    pub async fn leave_guild(&self, guild: Id) -> Result<(), RestError> {
        let path = format!("/users/@me/guilds/{guild}");
        let body = json!({"lurking": false});
        self.call(
            Method::DELETE,
            "DELETE /users/@me/guilds/:id",
            &path,
            Some(&body),
        )
        .await
        .map(drop)
    }

    /// Saves the order of the server bar and its folders in the account's
    /// settings. Only that part of the settings is sent, so nothing else
    /// changes.
    pub async fn set_guild_folders(
        &self,
        folders: &crate::folders::GuildFolders,
    ) -> Result<(), RestError> {
        let body = json!({"settings": folders.to_settings_proto()});
        self.call(
            Method::PATCH,
            "PATCH /users/@me/settings-proto/1",
            "/users/@me/settings-proto/1",
            Some(&body),
        )
        .await
        .map(drop)
    }

    /// Mutes or unmutes a server, or one channel of it.
    pub async fn set_muted(
        &self,
        guild: Option<Id>,
        channel: Option<Id>,
        muted: bool,
        until: Option<(u32, String)>,
    ) -> Result<(), RestError> {
        let guild = guild.map_or("@me".to_owned(), |id| id.to_string());
        let path = format!("/users/@me/guilds/{guild}/settings");
        let change = match (muted, until) {
            (true, Some((seconds, end))) => json!({"muted": true,
                "mute_config": {"selected_time_window": seconds, "end_time": end}}),
            (true, None) => json!({"muted": true,
                "mute_config": {"selected_time_window": -1, "end_time": null}}),
            (false, _) => json!({"muted": false}),
        };
        let body = match channel {
            Some(channel) => json!({"channel_overrides": {channel.to_string(): change}}),
            None => change,
        };
        self.call(
            Method::PATCH,
            "PATCH /users/@me/guilds/:id/settings",
            &path,
            Some(&body),
        )
        .await
        .map(drop)
    }

    /// Changes the notification settings of a server, or of direct messages
    /// when `guild` is none. Only the fields in `body` change.
    pub async fn patch_guild_settings(
        &self,
        guild: Option<Id>,
        body: &Value,
    ) -> Result<(), RestError> {
        let guild = guild.map_or("@me".to_owned(), |id| id.to_string());
        let path = format!("/users/@me/guilds/{guild}/settings");
        self.call(
            Method::PATCH,
            "PATCH /users/@me/guilds/:id/settings",
            &path,
            Some(body),
        )
        .await
        .map(drop)
    }

    /// Sets the user's own nickname in a server; `None` removes it.
    pub async fn set_nick(&self, guild: Id, nick: Option<&str>) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/members/@me");
        let body = json!({"nick": nick});
        self.call(
            Method::PATCH,
            "PATCH /guilds/:id/members/@me",
            &path,
            Some(&body),
        )
        .await
        .map(drop)
    }

    /// Sets the name the user is shown by; `None` falls back to the
    /// username.
    pub async fn set_display_name(&self, name: Option<&str>) -> Result<(), RestError> {
        let body = json!({"global_name": name});
        self.call(Method::PATCH, "PATCH /users/@me", "/users/@me", Some(&body))
            .await
            .map(drop)
    }

    /// The "about me" text, pronouns and banner of a user.
    /// A user's profile as the card of a member shows it. `guild` is the
    /// server the card was opened in, if any.
    pub async fn get_profile(&self, user: Id, guild: Option<Id>) -> Result<Profile, RestError> {
        let mut path = format!(
            "/users/{user}/profile?type=popout&with_mutual_guilds=true&with_mutual_friends=true&with_mutual_friends_count=false"
        );
        if let Some(guild) = guild {
            path.push_str(&format!("&guild_id={guild}"));
        }
        let response = self
            .call(Method::GET, "GET /users/:id/profile", &path, None)
            .await?;
        let mut body: Value = response.json().await?;
        let badges = serde_json::from_value(body["badges"].take()).unwrap_or_default();
        let mutual_guilds = body["mutual_guilds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|guild| guild["id"].as_str()?.parse().ok().map(Id))
            .collect();
        let text = |field: &str| {
            body["user_profile"][field]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        let banner = body["user_profile"]["banner"]
            .as_str()
            .or(body["user"]["banner"].as_str())
            .map(str::to_owned);
        let accent = body["user_profile"]["accent_color"]
            .as_u64()
            .or(body["user"]["accent_color"].as_u64())
            .and_then(|color| u32::try_from(color).ok());
        let games = body["widgets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|widget| widget["data"]["type"] == "played_games")
            .flat_map(|widget| widget["data"]["games"].as_array().into_iter().flatten())
            .filter_map(|game| game["game_id"].as_str()?.parse().ok().map(Id))
            .collect();
        Ok(Profile {
            user,
            badges,
            mutual_guilds,
            games,
            bio: text("bio"),
            pronouns: text("pronouns"),
            banner,
            accent,
        })
    }

    /// The accounts of other services linked to the user's own.
    pub async fn connections(&self) -> Result<Vec<Connection>, RestError> {
        Ok(self
            .call(
                Method::GET,
                "GET /users/@me/connections",
                "/users/@me/connections",
                None,
            )
            .await?
            .json()
            .await?)
    }

    /// Names and covers of games, in the order asked.
    pub async fn games(&self, ids: &[Id]) -> Result<Vec<Game>, RestError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let query: Vec<String> = ids.iter().map(|id| format!("game_ids={id}")).collect();
        let path = format!("/games?{}", query.join("&"));
        let body: Value = self
            .call(Method::GET, "GET /games", &path, None)
            .await?
            .json()
            .await?;
        let text = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        let mut found: Vec<Game> = body
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|game| {
                Some(Game {
                    id: Id(game["id"].as_str()?.parse().ok()?),
                    name: game["name"].as_str().unwrap_or_default().to_owned(),
                    cover: text(&game["media"]["cover"]["value"])
                        .or_else(|| text(&game["media"]["cover_url"])),
                    icon: text(&game["icon_hash"]),
                })
            })
            .collect();
        found.sort_by_key(|game| ids.iter().position(|id| *id == game.id));
        Ok(found)
    }

    /// Sets the user's own "about me" text and pronouns.
    pub async fn set_profile(&self, bio: &str, pronouns: &str) -> Result<(), RestError> {
        let body = json!({"bio": bio, "pronouns": pronouns});
        self.call(
            Method::PATCH,
            "PATCH /users/@me/profile",
            "/users/@me/profile",
            Some(&body),
        )
        .await
        .map(drop)
    }

    /// Changes a channel: its name, topic, slow mode and the like.
    pub async fn edit_channel(&self, channel: Id, body: &Value) -> Result<(), RestError> {
        let path = format!("/channels/{channel}");
        self.call(Method::PATCH, "PATCH /channels/:id", &path, Some(body))
            .await
            .map(drop)
    }

    /// Creates a channel in a server.
    pub async fn create_channel(&self, guild: Id, body: &Value) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/channels");
        self.call(Method::POST, "POST /guilds/:id/channels", &path, Some(body))
            .await
            .map(drop)
    }

    pub async fn delete_channel(&self, channel: Id) -> Result<(), RestError> {
        let path = format!("/channels/{channel}");
        self.call(Method::DELETE, "DELETE /channels/:id", &path, None)
            .await
            .map(drop)
    }

    /// Creates an invite to a channel that lasts `max_age` seconds (0 for
    /// ever) and returns its code.
    pub async fn create_invite(&self, channel: Id, max_age: u32) -> Result<String, RestError> {
        let path = format!("/channels/{channel}/invites");
        let body = json!({"max_age": max_age, "max_uses": 0, "temporary": false});
        let response = self
            .call(
                Method::POST,
                "POST /channels/:id/invites",
                &path,
                Some(&body),
            )
            .await?;
        let body: Value = response.json().await?;
        Ok(body["code"].as_str().unwrap_or_default().to_owned())
    }

    /// Changes a server, such as its name.
    pub async fn edit_guild(&self, guild: Id, body: &Value) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}");
        self.call(Method::PATCH, "PATCH /guilds/:id", &path, Some(body))
            .await
            .map(drop)
    }

    /// Changes another member of a server: nickname, timeout.
    pub async fn edit_member(&self, guild: Id, user: Id, body: &Value) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/members/{user}");
        self.call(
            Method::PATCH,
            "PATCH /guilds/:id/members/:id",
            &path,
            Some(body),
        )
        .await
        .map(drop)
    }

    /// Gives a member a role or takes it away.
    pub async fn set_role(
        &self,
        guild: Id,
        user: Id,
        role: Id,
        has: bool,
    ) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/members/{user}/roles/{role}");
        let method = if has { Method::PUT } else { Method::DELETE };
        self.call(method, "PUT /guilds/:id/members/:id/roles/:id", &path, None)
            .await
            .map(drop)
    }

    /// Everyone banned from a server (the first thousand).
    pub async fn get_bans(&self, guild: Id) -> Result<Vec<Ban>, RestError> {
        let path = format!("/guilds/{guild}/bans?limit=1000");
        let response = self
            .call(Method::GET, "GET /guilds/:id/bans", &path, None)
            .await?;
        let body: Value = response.json().await?;
        let bans = body.as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(bans
            .iter()
            .filter_map(|ban| {
                Some(Ban {
                    user: serde_json::from_value(ban.get("user")?.clone()).ok()?,
                    reason: ban["reason"].as_str().map(str::to_owned),
                })
            })
            .collect())
    }

    pub async fn unban(&self, guild: Id, user: Id) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/bans/{user}");
        self.call(Method::DELETE, "DELETE /guilds/:id/bans/:id", &path, None)
            .await
            .map(drop)
    }

    /// The newest entries of a server's audit log, newest first.
    pub async fn get_audit_log(&self, guild: Id) -> Result<Vec<AuditEntry>, RestError> {
        let path = format!("/guilds/{guild}/audit-logs?limit=50");
        let response = self
            .call(Method::GET, "GET /guilds/:id/audit-logs", &path, None)
            .await?;
        let body: Value = response.json().await?;
        let users: Vec<User> = body["users"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|user| serde_json::from_value(user.clone()).ok())
            .collect();
        let id_of = |value: &Value| value.as_str().and_then(|id| id.parse::<u64>().ok()).map(Id);
        let user_of = |id: Option<Id>| users.iter().find(|user| Some(user.id) == id).cloned();
        let entries = body["audit_log_entries"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        Ok(entries
            .iter()
            .filter_map(|entry| {
                let target_id = id_of(&entry["target_id"]);
                Some(AuditEntry {
                    id: id_of(&entry["id"])?,
                    user: user_of(id_of(&entry["user_id"])),
                    action: u16::try_from(entry["action_type"].as_u64()?).ok()?,
                    target_id,
                    target_user: user_of(target_id),
                    reason: entry["reason"].as_str().map(str::to_owned),
                })
            })
            .collect())
    }

    /// Sets what a role (or, with `member`, one member) is allowed and
    /// denied in a channel, beyond what its roles say.
    pub async fn set_overwrite(
        &self,
        channel: Id,
        target: Id,
        member: bool,
        allow: u64,
        deny: u64,
    ) -> Result<(), RestError> {
        let path = format!("/channels/{channel}/permissions/{target}");
        let body =
            json!({"type": u8::from(member), "allow": allow.to_string(), "deny": deny.to_string()});
        self.call(
            Method::PUT,
            "PUT /channels/:id/permissions/:id",
            &path,
            Some(&body),
        )
        .await
        .map(drop)
    }

    pub async fn delete_overwrite(&self, channel: Id, target: Id) -> Result<(), RestError> {
        let path = format!("/channels/{channel}/permissions/{target}");
        self.call(
            Method::DELETE,
            "DELETE /channels/:id/permissions/:id",
            &path,
            None,
        )
        .await
        .map(drop)
    }

    /// Creates a role with Discord's defaults ("new role", no color).
    pub async fn create_role(&self, guild: Id) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/roles");
        let body = json!({"name": "new role"});
        self.call(Method::POST, "POST /guilds/:id/roles", &path, Some(&body))
            .await
            .map(drop)
    }

    /// Changes a role: name, color, permissions and the like.
    pub async fn edit_role(&self, guild: Id, role: Id, body: &Value) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/roles/{role}");
        self.call(
            Method::PATCH,
            "PATCH /guilds/:id/roles/:id",
            &path,
            Some(body),
        )
        .await
        .map(drop)
    }

    pub async fn delete_role(&self, guild: Id, role: Id) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/roles/{role}");
        self.call(Method::DELETE, "DELETE /guilds/:id/roles/:id", &path, None)
            .await
            .map(drop)
    }

    /// Removes a member from a server; they can come back with an invite.
    pub async fn kick(&self, guild: Id, user: Id) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/members/{user}");
        self.call(
            Method::DELETE,
            "DELETE /guilds/:id/members/:id",
            &path,
            None,
        )
        .await
        .map(drop)
    }

    /// Bans a user from a server, deleting what they wrote in the last
    /// `delete_seconds`.
    pub async fn ban(&self, guild: Id, user: Id, delete_seconds: u32) -> Result<(), RestError> {
        let path = format!("/guilds/{guild}/bans/{user}");
        let body = json!({"delete_message_seconds": delete_seconds});
        self.call(Method::PUT, "PUT /guilds/:id/bans/:id", &path, Some(&body))
            .await
            .map(drop)
    }

    /// Starts ringing the other participants of a private channel.
    pub async fn ring(&self, channel: Id) -> Result<(), RestError> {
        let path = format!("/channels/{channel}/call/ring");
        let body = json!({"recipients": null});
        self.call(
            Method::POST,
            "POST /channels/:id/call/ring",
            &path,
            Some(&body),
        )
        .await
        .map(drop)
    }

    /// Fetches up to `limit` messages, newest first, optionally only those
    /// older than `before`. Messages that cannot be decoded are skipped.
    pub async fn get_messages(
        &self,
        channel: Id,
        before: Option<Id>,
        limit: u8,
    ) -> Result<Vec<Message>, RestError> {
        let route = format!("GET /channels/{channel}/messages");
        let limit = limit.clamp(1, MAX_PAGE_SIZE);
        let response = self
            .execute(&route, || {
                let mut request = self
                    .request(Method::GET, &format!("/channels/{channel}/messages"))
                    .query(&[("limit", limit.to_string())]);
                if let Some(before) = before {
                    request = request.query(&[("before", before.to_string())]);
                }
                request
            })
            .await?;
        Self::messages_from(response).await
    }

    /// Sets the user's votes in a poll; an empty list takes them back.
    pub async fn vote_poll(
        &self,
        channel: Id,
        message: Id,
        answers: &[u32],
    ) -> Result<(), RestError> {
        let route = format!("PUT /channels/{channel}/polls/:id/answers/@me");
        let path = format!("/channels/{channel}/polls/{message}/answers/@me");
        let answers: Vec<String> = answers.iter().map(u32::to_string).collect();
        let body = json!({"answer_ids": answers});
        self.execute(&route, || self.request(Method::PUT, &path).json(&body))
            .await?;
        Ok(())
    }

    pub async fn send_message(
        &self,
        channel: Id,
        message: &CreateMessage,
    ) -> Result<Message, RestError> {
        #[derive(Serialize)]
        struct Body<'a> {
            content: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            nonce: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            message_reference: Option<Value>,
            #[serde(skip_serializing_if = "<[Id]>::is_empty")]
            sticker_ids: &'a [Id],
            #[serde(skip_serializing_if = "Option::is_none")]
            allowed_mentions: Option<Value>,
        }
        let body = Body {
            content: &message.content,
            nonce: message.nonce.as_deref(),
            message_reference: match message.forward {
                Some((from, id)) => Some(json!({"type": 1, "channel_id": from, "message_id": id})),
                None => message.reply_to.map(|id| json!({"message_id": id})),
            },
            sticker_ids: &message.stickers,
            allowed_mentions: (message.reply_to.is_some() && message.silent_reply)
                .then(|| json!({"parse": ["users", "roles", "everyone"], "replied_user": false})),
        };
        let route = format!("POST /channels/{channel}/messages");
        let path = format!("/channels/{channel}/messages");
        let response = if message.attachments.is_empty() {
            self.execute(&route, || self.request(Method::POST, &path).json(&body))
                .await?
        } else {
            let payload = serde_json::to_string(&body).unwrap_or_default();
            self.execute(&route, || {
                let mut form =
                    reqwest::multipart::Form::new().text("payload_json", payload.clone());
                for (index, upload) in message.attachments.iter().enumerate() {
                    let part = reqwest::multipart::Part::bytes(upload.bytes.clone())
                        .file_name(upload.filename.clone());
                    form = form.part(format!("files[{index}]"), part);
                }
                self.request(Method::POST, &path)
                    .timeout(Duration::from_secs(600))
                    .multipart(form)
            })
            .await?
        };
        Ok(response.json().await?)
    }

    pub async fn edit_message(
        &self,
        channel: Id,
        message: Id,
        content: &str,
    ) -> Result<Message, RestError> {
        let route = format!("PATCH /channels/{channel}/messages/:id");
        let body = json!({"content": content});
        let response = self
            .execute(&route, || {
                self.request(
                    Method::PATCH,
                    &format!("/channels/{channel}/messages/{message}"),
                )
                .json(&body)
            })
            .await?;
        Ok(response.json().await?)
    }

    pub async fn delete_message(&self, channel: Id, message: Id) -> Result<(), RestError> {
        let route = format!("DELETE /channels/{channel}/messages/:id");
        self.execute(&route, || {
            self.request(
                Method::DELETE,
                &format!("/channels/{channel}/messages/{message}"),
            )
        })
        .await?;
        Ok(())
    }

    /// Marks a channel as read up to `message`.
    pub async fn ack_message(&self, channel: Id, message: Id) -> Result<(), RestError> {
        let route = format!("POST /channels/{channel}/messages/:id/ack");
        let body = json!({"token": null});
        self.execute(&route, || {
            self.request(
                Method::POST,
                &format!("/channels/{channel}/messages/{message}/ack"),
            )
            .json(&body)
        })
        .await?;
        Ok(())
    }

    /// Marks several channels as read in one request, each up to its
    /// message. At most [`MAX_BULK_ACK`] pairs are sent; the rest is left out.
    pub async fn ack_bulk(&self, read: &[(Id, Id)]) -> Result<(), RestError> {
        let states: Vec<Value> = read
            .iter()
            .take(MAX_BULK_ACK)
            .map(|(channel, message)| {
                json!({
                    "channel_id": channel.to_string(),
                    "message_id": message.to_string(),
                    "read_state_type": 0,
                })
            })
            .collect();
        if states.is_empty() {
            return Ok(());
        }
        let body = json!({"read_states": states});
        self.call(
            Method::POST,
            "POST /read-states/ack-bulk",
            "/read-states/ack-bulk",
            Some(&body),
        )
        .await
        .map(drop)
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base_url))
    }

    /// Sends a request, honoring rate limits, and maps error statuses.
    /// `build` is called once per attempt.
    async fn execute(
        &self,
        route: &str,
        build: impl Fn() -> RequestBuilder,
    ) -> Result<Response, RestError> {
        let mut attempt = 0;
        loop {
            self.limiter
                .wait(route, MAX_RETRY_WAIT)
                .await
                .map_err(|blocked| match blocked {
                    Blocked::For(retry_after) => RestError::RateLimited { retry_after },
                    Blocked::Unauthorized => RestError::Unauthorized,
                })?;
            let response = build().send().await?;
            self.limiter.observe(route, response.headers());

            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            let headers = response.headers().clone();
            let body: Value = response.json().await.unwrap_or(Value::Null);
            // A limit shared with everyone else on a resource is not held
            // against this client.
            let shared = headers
                .get("x-ratelimit-scope")
                .is_some_and(|scope| scope == "shared");
            if matches!(
                status,
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
            ) && !shared
            {
                self.limiter.refused();
            }
            return Err(match status {
                StatusCode::TOO_MANY_REQUESTS => {
                    let Some(told) = body["retry_after"]
                        .as_f64()
                        .or_else(|| number(&headers, "retry-after"))
                    else {
                        // Not an answer of the API at all: the address
                        // itself is being turned away. Everything stops for
                        // a while and nothing is tried again by itself.
                        self.limiter.block(route, true, EDGE_BLOCK_WAIT);
                        return Err(RestError::RateLimited {
                            retry_after: EDGE_BLOCK_WAIT,
                        });
                    };
                    let retry_after = seconds(told);
                    let global = body["global"].as_bool().unwrap_or(false)
                        || headers.contains_key("x-ratelimit-global");
                    // Without a body from the API the answer came from the
                    // edge, which counts for every route.
                    let global = global || body.get("retry_after").is_none();
                    self.limiter
                        .block(route, global, retry_after + RETRY_MARGIN);
                    if attempt < MAX_RETRIES && retry_after <= MAX_RETRY_WAIT {
                        attempt += 1;
                        continue;
                    }
                    RestError::RateLimited { retry_after }
                }
                StatusCode::UNAUTHORIZED => {
                    // Code 0 is the token itself; other codes ask for
                    // something more, such as a second factor.
                    if body["code"].as_u64().unwrap_or(0) == 0 {
                        self.limiter.unauthorized();
                    }
                    RestError::Unauthorized
                }
                StatusCode::FORBIDDEN => RestError::Forbidden,
                StatusCode::NOT_FOUND => RestError::NotFound,
                _ if body.get("captcha_key").is_some() => RestError::CaptchaRequired,
                other => RestError::Http(other.as_u16()),
            });
        }
    }
}
