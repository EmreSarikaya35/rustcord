use std::fmt;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};

use crate::Id;
use crate::model::Message;
use crate::rest::RestError;
use crate::rest::ratelimit::{Limiter, seconds};

/// How many times a rate-limited request is retried before giving up.
const MAX_RETRIES: u32 = 3;

/// Longest rate limit the client waits out itself. Anything longer is
/// reported to the caller instead of silently hanging.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);

/// Most messages the API returns per page.
const MAX_PAGE_SIZE: u8 = 100;

const USER_AGENT: &str = concat!("rustcord/", env!("CARGO_PKG_VERSION"));

pub struct Client {
    http: reqwest::Client,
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
}

impl Client {
    pub fn new(token: &str, base_url: &str) -> Result<Self, RestError> {
        let mut authorization =
            HeaderValue::from_str(token).map_err(|_| RestError::InvalidToken)?;
        authorization.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, authorization);
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            limiter: Limiter::default(),
        })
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
        match response.json::<Value>().await? {
            Value::Array(items) => Ok(items
                .into_iter()
                .filter_map(|item| serde_json::from_value(item).ok())
                .collect()),
            _ => Err(RestError::Decode("expected an array of messages".into())),
        }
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
        }
        let body = Body {
            content: &message.content,
            nonce: message.nonce.as_deref(),
            message_reference: message.reply_to.map(|id| json!({"message_id": id})),
        };
        let route = format!("POST /channels/{channel}/messages");
        let response = self
            .execute(&route, || {
                self.request(Method::POST, &format!("/channels/{channel}/messages"))
                    .json(&body)
            })
            .await?;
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
                .map_err(|retry_after| RestError::RateLimited { retry_after })?;
            let response = build().send().await?;
            self.limiter.observe(route, response.headers());

            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            let body: Value = response.json().await.unwrap_or(Value::Null);
            return Err(match status {
                StatusCode::TOO_MANY_REQUESTS => {
                    let retry_after = seconds(body["retry_after"].as_f64().unwrap_or(1.0));
                    let global = body["global"].as_bool().unwrap_or(false);
                    self.limiter.block(route, global, retry_after);
                    if attempt < MAX_RETRIES && retry_after <= MAX_RETRY_WAIT {
                        attempt += 1;
                        continue;
                    }
                    RestError::RateLimited { retry_after }
                }
                StatusCode::UNAUTHORIZED => RestError::Unauthorized,
                StatusCode::FORBIDDEN => RestError::Forbidden,
                StatusCode::NOT_FOUND => RestError::NotFound,
                _ if body.get("captcha_key").is_some() => RestError::CaptchaRequired,
                other => RestError::Http(other.as_u16()),
            });
        }
    }
}
