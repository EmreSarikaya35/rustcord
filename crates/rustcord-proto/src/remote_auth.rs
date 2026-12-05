//! Logging in by scanning a QR code with the Discord app on a phone.
//!
//! The desktop side of Discord's remote authentication: a short-lived RSA
//! key is made here, its fingerprint is shown as a QR code, the phone
//! approves, and the token comes back encrypted to that key. No password is
//! typed and no captcha is asked for on this side.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use rsa::pkcs8::EncodePublicKey;
use rsa::sha2::{Digest, Sha256};
use rsa::{PrivateKey, PublicKey};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::client::ClientProperties;
use crate::rest;

pub const DEFAULT_REMOTE_AUTH_URL: &str = "wss://remote-auth-gateway.discord.gg/?v=2";

/// The key pair of one attempt. It never leaves memory.
pub struct Keys {
    private: PrivateKey,
    public_der: Vec<u8>,
}

impl Keys {
    /// Makes a 2048-bit key. Takes a moment: call it off the async threads.
    pub fn generate() -> Result<Self, String> {
        let private = PrivateKey::new(&mut getrandom::SysRng, 2048).map_err(|e| e.to_string())?;
        Self::from_private(private)
    }

    fn from_private(private: PrivateKey) -> Result<Self, String> {
        let public: PublicKey = private.to_public_key();
        let public_der = public
            .to_public_key_der()
            .map_err(|e| e.to_string())?
            .as_bytes()
            .to_vec();
        Ok(Self {
            private,
            public_der,
        })
    }

    /// The public key as Discord wants it: base64 of its SPKI encoding.
    pub fn encoded_public_key(&self) -> String {
        STANDARD.encode(&self.public_der)
    }

    /// What the QR code carries: the hash of the public key.
    pub fn fingerprint(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(&self.public_der))
    }

    /// Opens something the server or the phone encrypted to this key.
    pub fn decrypt(&self, base64: &str) -> Result<Vec<u8>, String> {
        let sealed = STANDARD
            .decode(base64.trim())
            .map_err(|e| format!("not base64: {e}"))?;
        self.private
            .oaep_decrypt::<Sha256>(&sealed)
            .map_err(|e| e.to_string())
    }
}

/// Who scanned the code, as the phone tells before the user approves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedUser {
    pub id: String,
    pub discriminator: String,
    /// The avatar's hash, if the user has one.
    pub avatar: Option<String>,
    pub username: String,
}

impl ScannedUser {
    /// Reads `id:discriminator:avatar:username`.
    pub fn parse(payload: &str) -> Option<Self> {
        let mut parts = payload.splitn(4, ':');
        let (id, discriminator, avatar, username) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        Some(Self {
            id: id.to_owned(),
            discriminator: discriminator.to_owned(),
            avatar: (avatar != "0" && !avatar.is_empty()).then(|| avatar.to_owned()),
            username: username.to_owned(),
        })
    }
}

/// A step of an attempt, in the order they happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// The address to show as a QR code.
    Code(String),
    /// The phone scanned it; the user has yet to approve there.
    Scanned(ScannedUser),
    /// The user approved. The account's token.
    Token(String),
    /// The user declined on the phone.
    Cancelled,
    /// Nobody scanned in time. Start again for a fresh code.
    Expired,
    /// Discord wants a captcha before it hands over the token.
    CaptchaRequired,
    Failed(String),
}

pub struct Config {
    pub gateway_url: String,
    pub api_url: String,
    pub properties: ClientProperties,
}

/// Runs one attempt and reports its steps. It ends after `Token`,
/// `Cancelled`, `Expired`, `CaptchaRequired` or `Failed`, or when the
/// receiver is dropped. Dropping the future abandons the attempt.
pub async fn run(config: Config, updates: mpsc::Sender<Update>) {
    let last = match attempt(&config, &updates).await {
        Ok(update) => update,
        Err(error) => Update::Failed(error),
    };
    let _ = updates.send(last).await;
}

async fn attempt(config: &Config, updates: &mpsc::Sender<Update>) -> Result<Update, String> {
    let keys = tokio::task::spawn_blocking(Keys::generate)
        .await
        .map_err(|e| e.to_string())??;

    let mut request = config
        .gateway_url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let headers = request.headers_mut();
    headers.insert("Origin", "https://discord.com".parse().expect("static"));
    if let Ok(agent) = config.properties.browser_user_agent.parse() {
        headers.insert("User-Agent", agent);
    }
    let (socket, _) = tokio::time::timeout(Duration::from_secs(15), connect_async(request))
        .await
        .map_err(|_| "the connection timed out".to_owned())?
        .map_err(|e| e.to_string())?;
    let (mut sink, mut stream) = socket.split();

    let mut heartbeat = tokio::time::interval(Duration::from_secs(40));
    let mut acked = true;
    let mut deadline = Box::pin(tokio::time::sleep(Duration::from_secs(300)));
    loop {
        tokio::select! {
            () = &mut deadline => return Ok(Update::Expired),
            _ = heartbeat.tick() => {
                if !acked {
                    return Err("the connection went silent".to_owned());
                }
                acked = false;
                send(&mut sink, json!({"op": "heartbeat"})).await?;
            }
            frame = stream.next() => {
                let text = match frame {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(frame))) => {
                        let code = frame.map_or(1000, |frame| u16::from(frame.code));
                        return Ok(if code == 4003 {
                            Update::Expired
                        } else {
                            Update::Failed(format!("the connection was closed ({code})"))
                        });
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => return Err(error.to_string()),
                    None => return Err("the connection was closed".to_owned()),
                };
                let Ok(frame) = serde_json::from_str::<Value>(&text) else { continue };
                let field = |name: &str| frame[name].as_str().unwrap_or_default();
                match field("op") {
                    "hello" => {
                        let interval = frame["heartbeat_interval"].as_u64().unwrap_or(41_250);
                        let timeout = frame["timeout_ms"].as_u64().unwrap_or(120_000);
                        let period = Duration::from_millis(interval.clamp(1_000, 120_000));
                        heartbeat = tokio::time::interval_at(
                            tokio::time::Instant::now() + period,
                            period,
                        );
                        acked = true;
                        deadline = Box::pin(tokio::time::sleep(Duration::from_millis(timeout)));
                        send(
                            &mut sink,
                            json!({"op": "init", "encoded_public_key": keys.encoded_public_key()}),
                        )
                        .await?;
                    }
                    "heartbeat_ack" => acked = true,
                    "nonce_proof" => {
                        let nonce = keys.decrypt(field("encrypted_nonce"))?;
                        send(
                            &mut sink,
                            json!({"op": "nonce_proof", "nonce": URL_SAFE_NO_PAD.encode(nonce)}),
                        )
                        .await?;
                    }
                    "pending_remote_init" => {
                        // A fingerprint that is not ours would have the phone
                        // approve somebody else's key.
                        if field("fingerprint") != keys.fingerprint() {
                            return Err("the server answered for another key".to_owned());
                        }
                        let code = format!("https://discord.com/ra/{}", keys.fingerprint());
                        if updates.send(Update::Code(code)).await.is_err() {
                            return Err("abandoned".to_owned());
                        }
                    }
                    "pending_ticket" => {
                        let payload = keys.decrypt(field("encrypted_user_payload"))?;
                        let user = ScannedUser::parse(&String::from_utf8_lossy(&payload))
                            .ok_or("the phone sent an unreadable user")?;
                        if updates.send(Update::Scanned(user)).await.is_err() {
                            return Err("abandoned".to_owned());
                        }
                    }
                    "pending_login" => {
                        return exchange(config, &keys, field("ticket")).await;
                    }
                    "cancel" => return Ok(Update::Cancelled),
                    _ => {}
                }
            }
        }
    }
}

async fn send<S>(sink: &mut S, frame: Value) -> Result<(), String>
where
    S: SinkExt<Message> + Unpin,
    S::Error: std::fmt::Display,
{
    sink.send(Message::text(frame.to_string()))
        .await
        .map_err(|e| e.to_string())
}

/// Trades the ticket for the token, which comes encrypted to our key.
async fn exchange(config: &Config, keys: &Keys, ticket: &str) -> Result<Update, String> {
    let sealed = match rest::remote_auth_login(&config.api_url, &config.properties, ticket).await {
        Ok(sealed) => sealed,
        Err(crate::rest::RestError::CaptchaRequired) => return Ok(Update::CaptchaRequired),
        Err(error) => return Err(error.to_string()),
    };
    let token = keys.decrypt(&sealed)?;
    String::from_utf8(token)
        .map(Update::Token)
        .map_err(|_| "the token was unreadable".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs8::DecodePublicKey;
    use tokio::net::TcpListener;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn seal(public_key_base64: &str, plain: &[u8]) -> String {
        let der = STANDARD.decode(public_key_base64).unwrap();
        let key = PublicKey::from_public_key_der(&der).unwrap();
        STANDARD.encode(key.oaep_encrypt::<Sha256>(plain).unwrap())
    }

    #[test]
    fn the_scanned_user_is_read_from_its_colon_separated_form() {
        let user = ScannedUser::parse("123:0:abcdef:mey:us").unwrap();
        assert_eq!(user.id, "123");
        assert_eq!(user.avatar.as_deref(), Some("abcdef"));
        // A colon in the name stays in the name.
        assert_eq!(user.username, "mey:us");
        assert_eq!(ScannedUser::parse("1:0:0:a").unwrap().avatar, None);
        assert_eq!(ScannedUser::parse("1:0:0"), None);
    }

    /// What the server does, with the phone's part played at once.
    async fn serve(listener: TcpListener, outcome: &'static str, lie: bool) {
        let (stream, _) = listener.accept().await.unwrap();
        let mut origin = None;
        let callback = |request: &tokio_tungstenite::tungstenite::handshake::server::Request,
                        response| {
            origin = request
                .headers()
                .get("origin")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            Ok(response)
        };
        let mut socket = tokio_tungstenite::accept_hdr_async(stream, callback)
            .await
            .unwrap();
        assert_eq!(origin.as_deref(), Some("https://discord.com"));
        let hello = json!({"op": "hello", "timeout_ms": 60_000, "heartbeat_interval": 41_250});
        socket.send(Message::text(hello.to_string())).await.unwrap();
        let mut key = String::new();
        let nonce = b"a nonce of some length".to_vec();
        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let frame: Value = serde_json::from_str(&text).unwrap();
            let reply = match frame["op"].as_str().unwrap() {
                "init" => {
                    key = frame["encoded_public_key"].as_str().unwrap().to_owned();
                    vec![json!({"op": "nonce_proof", "encrypted_nonce": seal(&key, &nonce)})]
                }
                "nonce_proof" => {
                    assert_eq!(
                        frame["nonce"].as_str().unwrap(),
                        URL_SAFE_NO_PAD.encode(&nonce)
                    );
                    let der = STANDARD.decode(&key).unwrap();
                    let fingerprint = if lie {
                        "somebody-elses".to_owned()
                    } else {
                        URL_SAFE_NO_PAD.encode(Sha256::digest(&der))
                    };
                    vec![
                        json!({"op": "pending_remote_init", "fingerprint": fingerprint}),
                        json!({"op": "pending_ticket",
                            "encrypted_user_payload": seal(&key, b"7:0:0:mrkaffin")}),
                        if outcome == "cancel" {
                            json!({"op": "cancel"})
                        } else {
                            json!({"op": "pending_login", "ticket": "the-ticket"})
                        },
                    ]
                }
                _ => Vec::new(),
            };
            for frame in reply {
                if socket.send(Message::text(frame.to_string())).await.is_err() {
                    return;
                }
            }
        }
    }

    async fn play(outcome: &'static str, lie: bool) -> Vec<Update> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gateway_url = format!("ws://{}/?v=2", listener.local_addr().unwrap());
        let api = MockServer::start().await;
        // The token is sealed to whatever key the client made, so the fake
        // API cannot know it: it answers with a marker the test swaps out.
        Mock::given(method("POST"))
            .and(path("/users/@me/remote-auth/login"))
            .and(body_json(json!({"ticket": "the-ticket"})))
            .respond_with(if outcome == "captcha" {
                ResponseTemplate::new(400)
                    .set_body_json(json!({"captcha_key": ["captcha-required"]}))
            } else {
                ResponseTemplate::new(200)
                    .set_body_json(json!({"encrypted_token": "bm90IHNlYWxlZA=="}))
            })
            .mount(&api)
            .await;
        let server = tokio::spawn(serve(listener, outcome, lie));
        let (sender, mut receiver) = mpsc::channel(8);
        let config = Config {
            gateway_url,
            api_url: api.uri(),
            properties: ClientProperties::default(),
        };
        run(config, sender).await;
        server.abort();
        let mut updates = Vec::new();
        while let Ok(update) = receiver.try_recv() {
            updates.push(update);
        }
        updates
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_scan_shows_the_code_then_the_user_then_asks_for_the_token() {
        let updates = play("login", false).await;
        let Update::Code(code) = &updates[0] else {
            panic!("no code: {updates:?}")
        };
        assert!(code.starts_with("https://discord.com/ra/"));
        assert!(matches!(&updates[1], Update::Scanned(user) if user.username == "mrkaffin"));
        // The fake API's answer is not sealed to our key, so opening it
        // fails: the ticket reached the API and nothing unsealed was trusted.
        assert!(matches!(&updates[2], Update::Failed(_)), "{updates:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn declining_on_the_phone_ends_the_attempt() {
        let updates = play("cancel", false).await;
        assert_eq!(updates.last(), Some(&Update::Cancelled));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_captcha_at_the_exchange_is_reported_as_such() {
        let updates = play("captcha", false).await;
        assert_eq!(updates.last(), Some(&Update::CaptchaRequired));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_fingerprint_of_another_key_shows_no_code() {
        let updates = play("login", true).await;
        assert!(
            matches!(updates.as_slice(), [Update::Failed(_)]),
            "{updates:?}"
        );
    }

    #[test]
    fn what_is_sealed_to_the_key_opens_and_the_fingerprint_is_its_hash() {
        let keys = Keys::generate().unwrap();
        let sealed = seal(&keys.encoded_public_key(), b"the token");
        assert_eq!(keys.decrypt(&sealed).unwrap(), b"the token");
        assert!(keys.decrypt("bm90IHNlYWxlZA==").is_err());
        let der = STANDARD.decode(keys.encoded_public_key()).unwrap();
        assert_eq!(
            keys.fingerprint(),
            URL_SAFE_NO_PAD.encode(Sha256::digest(&der))
        );
    }
}
