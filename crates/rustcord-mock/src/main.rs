//! A fake Discord server: gateway, HTTP API and CDN on one local port.
//!
//! It exists so that rustcord can be developed, driven and screenshotted
//! without touching the real service. Point the app at it with
//!
//! ```text
//! RUSTCORD_API_URL=http://127.0.0.1:4100/api/v9 \
//! RUSTCORD_GATEWAY_URL=ws://127.0.0.1:4100 \
//! RUSTCORD_CDN_URL=http://127.0.0.1:4100/cdn rustcord
//! ```
//!
//! and log in with the token `mock-token` (or any email with the password
//! `mock`). `POST /mock/emit {"t": "...", "d": {...}}` injects a gateway
//! event, which is how scripted scenarios are driven.

mod voice;
mod world;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, patch, post, put};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use world::{ME, TOKEN, World};

#[derive(Clone)]
struct App {
    world: Arc<Mutex<World>>,
    events: broadcast::Sender<(String, Value)>,
    voice: voice::VoiceServer,
    port: u16,
    /// The public key of the last QR code login, to seal its token to.
    remote_key: Arc<Mutex<Option<String>>>,
}

impl App {
    fn emit(&self, name: &str, d: Value) {
        let _ = self.events.send((name.to_owned(), d));
    }

    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.world
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

type Params = Query<HashMap<String, String>>;

#[tokio::main]
async fn main() {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or(4100);
    let base = format!("http://127.0.0.1:{port}");
    let app = App {
        world: Arc::new(Mutex::new(World::new(&base))),
        events: broadcast::channel(1024).0,
        // Voice media uses the UDP port of the same number.
        voice: voice::VoiceServer::start(port)
            .await
            .expect("UDP port is free"),
        port,
        remote_key: Arc::default(),
    };

    let api = Router::new()
        .route("/auth/login", post(login))
        .route("/auth/mfa/totp", post(login_totp))
        .route(
            "/channels/{channel}/messages",
            get(get_messages).post(send_message),
        )
        .route("/channels/{channel}/messages/search", get(search_channel))
        .route("/guilds/{guild}/messages/search", get(search_guild))
        .route(
            "/channels/{channel}/messages/{message}",
            patch(edit_message).delete(delete_message),
        )
        .route("/channels/{channel}/messages/{message}/ack", post(ack))
        .route("/read-states/ack-bulk", post(ack_bulk))
        .route("/channels/{channel}/typing", post(typing))
        .route(
            "/channels/{channel}/polls/{message}/answers/@me",
            put(vote_poll),
        )
        .route("/channels/{channel}/pins", get(pins))
        .route("/users/@me/mentions", get(mentions))
        .route("/gifs/trending", get(gifs_trending))
        .route("/gifs/search", get(gifs_search))
        .route("/sticker-packs", get(sticker_packs))
        .route("/games", get(games))
        .route("/users/@me/connections", get(connections))
        .route("/channels/{channel}/pins/{message}", put(pin).delete(unpin))
        .route(
            "/channels/{channel}/messages/{message}/reactions/{emoji}/@me",
            put(add_reaction),
        )
        .route(
            "/channels/{channel}/messages/{message}/reactions/{emoji}/{kind}/@me",
            delete(remove_reaction),
        )
        .route("/channels/{channel}/call/ring", post(no_content))
        .route("/users/@me/channels", post(create_dm))
        .route("/users/@me/notes/{user}", get(note).put(set_note))
        .route("/channels/{channel}/recipients/{user}", put(add_recipient))
        .route("/users/@me/guilds/{guild}/settings", patch(guild_settings))
        .route("/users/@me/settings-proto/1", patch(settings_proto))
        .route("/guilds/{guild}/members/@me", patch(set_nick))
        .route(
            "/guilds/{guild}/members/{user}",
            patch(edit_member).delete(remove_member),
        )
        .route(
            "/guilds/{guild}/members/{user}/roles/{role}",
            put(add_role).delete(remove_role),
        )
        .route("/guilds/{guild}/bans/{user}", put(ban_member).delete(unban))
        .route("/guilds/{guild}/bans", get(bans))
        .route("/guilds/{guild}/audit-logs", get(audit_log))
        .route(
            "/channels/{channel}/permissions/{target}",
            put(set_overwrite).delete(delete_overwrite),
        )
        .route("/guilds", post(create_guild))
        .route("/guilds/{guild}/roles", post(create_role))
        .route(
            "/guilds/{guild}/roles/{role}",
            patch(edit_role).delete(delete_role),
        )
        .route("/guilds/{guild}", patch(edit_guild))
        .route("/guilds/{guild}/channels", post(create_channel))
        .route(
            "/channels/{channel}",
            patch(edit_channel).delete(delete_channel),
        )
        .route("/channels/{channel}/invites", post(create_invite))
        .route("/users/@me", patch(set_display_name))
        .route("/users/@me/profile", patch(set_profile))
        .route("/users/{user}/profile", get(profile))
        .route("/users/@me/guilds/{guild}", delete(leave_guild))
        .route("/users/@me/relationships", post(add_friend))
        .route("/users/@me/remote-auth/login", post(remote_auth_login))
        .route(
            "/users/@me/relationships/{user}",
            put(no_content).delete(no_content),
        );

    let router = Router::new()
        .route("/", any(gateway))
        .route("/voice/", any(voice_gateway))
        .route("/remote-auth/", any(remote_auth_gateway))
        .route("/stream/", any(stream_gateway))
        .nest("/api/v9", api)
        .route("/cdn/{*path}", get(cdn))
        .route("/mock/emit", post(mock_emit))
        .route("/mock/settings-proto", get(mock_settings_proto))
        .with_state(app);

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("port is free");
    println!("mock server on {base}");
    axum::serve(listener, router).await.expect("server runs");
}

// ----- Gateway -----

async fn gateway(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| session(app, socket))
}

async fn voice_gateway(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| app.voice.session(socket, voice::Kind::Call))
}

async fn stream_gateway(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| app.voice.session(socket, voice::Kind::Stream))
}

async fn session(app: App, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let mut events = app.events.subscribe();
    let mut seq = 0u64;
    let mut identified = false;
    let hello = json!({"op": 10, "d": {"heartbeat_interval": 41250}});
    if sink.send(Message::text(hello.to_string())).await.is_err() {
        return;
    }
    loop {
        let mut out: Vec<Value> = Vec::new();
        tokio::select! {
            frame = stream.next() => {
                let Some(Ok(Message::Text(text))) = frame else { return };
                let Ok(frame) = serde_json::from_str::<Value>(&text) else { continue };
                let d = &frame["d"];
                match frame["op"].as_u64() {
                    Some(1) => out.push(json!({"op": 11})),
                    Some(2) => {
                        let second = d["token"] == SECOND_TOKEN;
                        if d["token"] != TOKEN && !second {
                            let _ = sink.send(Message::Close(Some(axum::extract::ws::CloseFrame {
                                code: 4004,
                                reason: "Authentication failed.".into(),
                            }))).await;
                            return;
                        }
                        identified = true;
                        let world = app.world();
                        let mut ready = world.ready();
                        if second {
                            // A second account, so that switching accounts can be tried.
                            ready["user"] = json!({"id": "9", "username": "kaffin.alt",
                                "global_name": "Kaffin Alt", "discriminator": "0", "avatar": null});
                        }
                        out.push(dispatch(&mut seq, "READY", ready));
                        out.push(dispatch(&mut seq, "READY_SUPPLEMENTAL", world.ready_supplemental()));
                    }
                    Some(6) => {
                        identified = true;
                        seq = d["seq"].as_u64().unwrap_or(0);
                        out.push(dispatch(&mut seq, "RESUMED", json!({})));
                    }
                    Some(37) => {
                        let world = app.world();
                        for (guild, sub) in d["subscriptions"].as_object().into_iter().flatten() {
                            if sub["channels"].as_object().is_some_and(|c| !c.is_empty()) {
                                out.push(dispatch(&mut seq, "GUILD_MEMBER_LIST_UPDATE", world.member_list(guild)));
                            }
                        }
                    }
                    Some(3) => {
                        let status = d["status"].as_str().unwrap_or("online");
                        out.push(dispatch(&mut seq, "SESSIONS_REPLACE", json!([{"session_id": "all", "status": status}])));
                        // What the session shows, as the others see it.
                        out.push(dispatch(&mut seq, "PRESENCE_UPDATE", json!({
                            "user": {"id": ME}, "status": status, "activities": d["activities"]
                        })));
                    }
                    Some(4) => {
                        let state = json!({
                            "guild_id": d["guild_id"], "channel_id": d["channel_id"], "user_id": ME,
                            "session_id": "mock-session", "self_mute": d["self_mute"], "self_deaf": d["self_deaf"],
                            "self_video": d["self_video"], "mute": false, "deaf": false, "suppress": false
                        });
                        app.emit("VOICE_STATE_UPDATE", state);
                        if !d["channel_id"].is_null() {
                            app.emit("VOICE_SERVER_UPDATE", json!({
                                "guild_id": d["guild_id"], "channel_id": d["channel_id"],
                                "token": "mock-voice-token",
                                "endpoint": format!("ws://127.0.0.1:{}/voice", app.port)
                            }));
                        }
                    }
                    // Sharing a screen (18) and watching one (20) are answered
                    // alike: the stream exists, and here is its server.
                    Some(op @ (18 | 20)) => {
                        let key = if op == 18 {
                            match d["guild_id"].as_str() {
                                Some(guild) => format!("guild:{guild}:{}:{ME}", d["channel_id"].as_str().unwrap_or("0")),
                                None => format!("call:{}:{ME}", d["channel_id"].as_str().unwrap_or("0")),
                            }
                        } else {
                            d["stream_key"].as_str().unwrap_or_default().to_owned()
                        };
                        app.emit("STREAM_CREATE", json!({
                            "stream_key": key, "rtc_server_id": "777000", "region": "mock",
                            "viewer_ids": [ME], "paused": false
                        }));
                        app.emit("STREAM_SERVER_UPDATE", json!({
                            "stream_key": key, "token": "mock-stream-token",
                            "endpoint": format!("ws://127.0.0.1:{}/stream", app.port)
                        }));
                        if op == 18 {
                            app.emit("VOICE_STATE_UPDATE", json!({
                                "guild_id": d["guild_id"], "channel_id": d["channel_id"], "user_id": ME,
                                "session_id": "mock-session", "self_mute": false, "self_deaf": false,
                                "self_stream": true, "mute": false, "deaf": false, "suppress": false
                            }));
                        }
                    }
                    Some(19) => {
                        app.emit("STREAM_DELETE", json!({
                            "stream_key": d["stream_key"], "reason": "user_requested"
                        }));
                        // Ending the own stream takes the LIVE mark away.
                        let key = d["stream_key"].as_str().unwrap_or_default();
                        let parts: Vec<&str> = key.split(':').collect();
                        if let ["guild", guild, channel, user] = parts.as_slice()
                            && *user == ME
                        {
                            app.emit("VOICE_STATE_UPDATE", json!({
                                "guild_id": guild, "channel_id": channel, "user_id": ME,
                                "session_id": "mock-session", "self_mute": false, "self_deaf": false,
                                "self_stream": false, "mute": false, "deaf": false, "suppress": false
                            }));
                        }
                    }
                    _ => {}
                }
            }
            event = events.recv() => {
                match event {
                    Ok((name, d)) if identified => out.push(dispatch(&mut seq, &name, d)),
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        }
        for frame in out {
            if sink.send(Message::text(frame.to_string())).await.is_err() {
                return;
            }
        }
    }
}

fn dispatch(seq: &mut u64, name: &str, d: Value) -> Value {
    *seq += 1;
    json!({"op": 0, "s": *seq, "t": name, "d": d})
}

// ----- HTTP API -----

fn authorized(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .is_some_and(|value| value == TOKEN || value == SECOND_TOKEN)
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"message": "401: Unauthorized", "code": 0})),
    )
        .into_response()
}

async fn login(Json(body): Json<Value>) -> Response {
    let login = body["login"].as_str().unwrap_or("");
    if body["password"] != "mock" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"message": "Invalid Form Body", "code": 50035})),
        )
            .into_response();
    }
    if login.contains("captcha") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"captcha_key": ["captcha-required"]})),
        )
            .into_response();
    }
    if login.contains("mfa") {
        return Json(json!({"mfa": true, "totp": true, "ticket": "mock-ticket", "user_id": ME}))
            .into_response();
    }
    if login.contains("second") {
        return Json(json!({"token": SECOND_TOKEN, "user_id": "9"})).into_response();
    }
    Json(json!({"token": TOKEN, "user_id": ME})).into_response()
}

/// The token of the second account: log in with an email containing "second".
const SECOND_TOKEN: &str = "mock-token-2";

async fn login_totp(Json(body): Json<Value>) -> Response {
    if body["ticket"] == "mock-ticket" && body["code"] == "123456" {
        Json(json!({"token": TOKEN})).into_response()
    } else {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"message": "Invalid two-factor code", "code": 60008})),
        )
            .into_response()
    }
}

async fn get_messages(
    State(app): State<App>,
    headers: HeaderMap,
    Path(channel): Path<String>,
    Query(params): Params,
) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    let limit = params
        .get("limit")
        .and_then(|l| l.parse().ok())
        .unwrap_or(50usize);
    let id = |key: &str| params.get(key).and_then(|v| v.parse::<u64>().ok());
    Json(
        app.world()
            .page(&channel, limit, id("before"), id("around")),
    )
    .into_response()
}

async fn send_message(
    State(app): State<App>,
    headers: HeaderMap,
    Path(channel): Path<String>,
    request: axum::extract::Request,
) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    let multipart = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("multipart/"));
    let (body, files) = if multipart {
        let Ok(mut form) =
            <Multipart as axum::extract::FromRequest<()>>::from_request(request, &()).await
        else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let mut body = Value::Null;
        let mut files = Vec::new();
        while let Ok(Some(field)) = form.next_field().await {
            let name = field.name().unwrap_or("").to_owned();
            let filename = field.file_name().map(str::to_owned);
            let Ok(bytes) = field.bytes().await else {
                continue;
            };
            if name == "payload_json" {
                body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            } else if let Some(filename) = filename {
                files.push((filename, bytes.len()));
            }
        }
        (body, files)
    } else {
        let Ok(bytes) = axum::body::to_bytes(request.into_body(), 1 << 24).await else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        (
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            Vec::new(),
        )
    };
    let content = body["content"].as_str().unwrap_or("");
    if content.contains("/fail") {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"message": "Missing Permissions", "code": 50013})),
        )
            .into_response();
    }
    let message = app
        .world()
        .create_message(&channel, ME, content, &body, &files);
    app.emit("MESSAGE_CREATE", message.clone());
    Json(message).into_response()
}

async fn vote_poll(
    State(app): State<App>,
    Path((channel, message)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    let answers: Vec<u64> = body["answer_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().and_then(|id| id.parse().ok()))
        .collect();
    let changes = app.world().vote(&channel, &message, &answers);
    for (answer, added) in changes {
        app.emit(
            if added {
                "MESSAGE_POLL_VOTE_ADD"
            } else {
                "MESSAGE_POLL_VOTE_REMOVE"
            },
            json!({"user_id": ME, "channel_id": channel, "message_id": message, "answer_id": answer}),
        );
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn edit_message(
    State(app): State<App>,
    Path((channel, message)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    let edited =
        app.world()
            .edit_message(&channel, &message, body["content"].as_str().unwrap_or(""));
    match edited {
        Some(message) => {
            app.emit("MESSAGE_UPDATE", message.clone());
            Json(message).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn delete_message(
    State(app): State<App>,
    Path((channel, message)): Path<(String, String)>,
) -> Response {
    if app.world().delete_message(&channel, &message) {
        app.emit(
            "MESSAGE_DELETE",
            json!({"id": message, "channel_id": channel}),
        );
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn ack(State(app): State<App>, Path((channel, message)): Path<(String, String)>) -> Response {
    app.emit(
        "MESSAGE_ACK",
        json!({"channel_id": channel, "message_id": message, "version": 1}),
    );
    Json(json!({"token": null})).into_response()
}

async fn ack_bulk(State(app): State<App>, Json(body): Json<Value>) -> StatusCode {
    for state in body["read_states"].as_array().into_iter().flatten() {
        app.emit(
            "MESSAGE_ACK",
            json!({
                "channel_id": state["channel_id"],
                "message_id": state["message_id"],
                "version": 1,
            }),
        );
    }
    StatusCode::NO_CONTENT
}

async fn typing() -> StatusCode {
    StatusCode::NO_CONTENT
}

/// Seals bytes to the public key a QR code login sent.
fn seal(public_key: &str, plain: &[u8]) -> Option<String> {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use rsa::pkcs8::DecodePublicKey;
    let der = STANDARD.decode(public_key).ok()?;
    let key = rsa::PublicKey::from_public_key_der(&der).ok()?;
    let sealed = key.oaep_encrypt::<rsa::sha2::Sha256>(plain).ok()?;
    Some(STANDARD.encode(sealed))
}

async fn remote_auth_gateway(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| remote_auth_session(app, socket))
}

/// The QR code login, with a phone that scans after fifteen seconds and
/// approves six seconds later.
async fn remote_auth_session(app: App, mut socket: WebSocket) {
    use base64::Engine;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    use rsa::sha2::{Digest, Sha256};
    let say = |frame: Value| Message::text(frame.to_string());
    let hello = json!({"op": "hello", "timeout_ms": 120_000, "heartbeat_interval": 41_250});
    if socket.send(say(hello)).await.is_err() {
        return;
    }
    let nonce = b"mock nonce 0123456789";
    let mut key = String::new();
    // When the phone's next step is due, and which one it is.
    let mut phone: Option<(tokio::time::Instant, u8)> = None;
    loop {
        let due = phone.map(|(at, _)| at);
        tokio::select! {
            () = async { tokio::time::sleep_until(due.unwrap()).await }, if due.is_some() => {
                let step = phone.map_or(0, |(_, step)| step);
                let frame = if step == 0 {
                    phone = Some((tokio::time::Instant::now() + std::time::Duration::from_secs(6), 1));
                    let Some(user) = seal(&key, b"1:0:0:MrKaffin") else { return };
                    json!({"op": "pending_ticket", "encrypted_user_payload": user})
                } else {
                    phone = None;
                    *app.remote_key.lock().expect("not poisoned") = Some(key.clone());
                    json!({"op": "pending_login", "ticket": "mock-ticket"})
                };
                if socket.send(say(frame)).await.is_err() {
                    return;
                }
            }
            frame = socket.next() => {
                let Some(Ok(Message::Text(text))) = frame else { return };
                let Ok(frame) = serde_json::from_str::<Value>(&text) else { continue };
                let reply = match frame["op"].as_str() {
                    Some("heartbeat") => json!({"op": "heartbeat_ack"}),
                    Some("init") => {
                        key = frame["encoded_public_key"].as_str().unwrap_or_default().to_owned();
                        let Some(sealed) = seal(&key, nonce) else { return };
                        json!({"op": "nonce_proof", "encrypted_nonce": sealed})
                    }
                    Some("nonce_proof") => {
                        if frame["nonce"].as_str() != Some(&URL_SAFE_NO_PAD.encode(nonce)) {
                            return;
                        }
                        let Ok(der) = STANDARD.decode(&key) else { return };
                        phone = Some((tokio::time::Instant::now() + std::time::Duration::from_secs(15), 0));
                        json!({"op": "pending_remote_init",
                            "fingerprint": URL_SAFE_NO_PAD.encode(Sha256::digest(&der))})
                    }
                    _ => continue,
                };
                if socket.send(say(reply)).await.is_err() {
                    return;
                }
            }
        }
    }
}

async fn remote_auth_login(State(app): State<App>, Json(body): Json<Value>) -> Response {
    let key = app.remote_key.lock().expect("not poisoned").clone();
    match (
        body["ticket"].as_str(),
        key.and_then(|key| seal(&key, TOKEN.as_bytes())),
    ) {
        (Some("mock-ticket"), Some(sealed)) => {
            Json(json!({"encrypted_token": sealed})).into_response()
        }
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// Any name is accepted but "nobody", which Discord would not find.
async fn add_friend(Json(body): Json<Value>) -> Response {
    if body["username"] == "nobody" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"code": 80004, "message": "No users with DiscordTag exist"})),
        )
            .into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn no_content() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn pins(State(app): State<App>, Path(channel): Path<String>) -> Response {
    Json(app.world().pins(&channel)).into_response()
}

async fn gifs_trending(State(app): State<App>) -> Response {
    Json(app.world().gifs_trending()).into_response()
}

async fn gifs_search(State(app): State<App>, Query(params): Params) -> Response {
    let query = params.get("q").map(String::as_str).unwrap_or("");
    Json(app.world().gifs_search(query)).into_response()
}

async fn sticker_packs(State(app): State<App>) -> Response {
    Json(app.world().sticker_packs()).into_response()
}

async fn games(State(app): State<App>, request: axum::extract::Request) -> Response {
    // The parameter is repeated, once per game.
    let ids: Vec<String> = request
        .uri()
        .query()
        .unwrap_or("")
        .split('&')
        .filter_map(|pair| pair.strip_prefix("game_ids="))
        .map(str::to_owned)
        .collect();
    Json(app.world().games(&ids)).into_response()
}

async fn connections() -> Response {
    Json(json!([
        {"type": "github", "id": "1", "name": "mrkaffin-dev", "verified": true, "visibility": 1},
        {"type": "spotify", "id": "2", "name": "MrKaffin", "verified": true, "visibility": 0}
    ]))
    .into_response()
}

async fn mentions(State(app): State<App>) -> Response {
    Json(app.world().mentions()).into_response()
}

async fn pin(
    State(app): State<App>,
    Path((channel, message)): Path<(String, String)>,
) -> StatusCode {
    app.world().set_pinned(&channel, &message, true);
    StatusCode::NO_CONTENT
}

async fn unpin(
    State(app): State<App>,
    Path((channel, message)): Path<(String, String)>,
) -> StatusCode {
    app.world().set_pinned(&channel, &message, false);
    StatusCode::NO_CONTENT
}

fn parse_emoji(segment: &str) -> Value {
    match segment.split_once(':') {
        Some((name, id)) => json!({"id": id, "name": name}),
        None => json!({"id": null, "name": segment}),
    }
}

async fn add_reaction(
    State(app): State<App>,
    Path((channel, message, emoji)): Path<(String, String, String)>,
) -> StatusCode {
    let emoji = parse_emoji(&emoji);
    app.world().react(&channel, &message, &emoji, true);
    app.emit(
        "MESSAGE_REACTION_ADD",
        json!({"user_id": ME, "channel_id": channel, "message_id": message, "emoji": emoji, "type": 0}),
    );
    StatusCode::NO_CONTENT
}

async fn remove_reaction(
    State(app): State<App>,
    Path((channel, message, emoji, _kind)): Path<(String, String, String, String)>,
) -> StatusCode {
    let emoji = parse_emoji(&emoji);
    app.world().react(&channel, &message, &emoji, false);
    app.emit(
        "MESSAGE_REACTION_REMOVE",
        json!({"user_id": ME, "channel_id": channel, "message_id": message, "emoji": emoji, "type": 0}),
    );
    StatusCode::NO_CONTENT
}

async fn search_channel(
    State(app): State<App>,
    Path(channel): Path<String>,
    Query(params): Params,
) -> Response {
    Json(app.world().search(None, Some(&channel), &params)).into_response()
}

async fn search_guild(
    State(app): State<App>,
    Path(guild): Path<String>,
    Query(params): Params,
) -> Response {
    let channel = params.get("channel_id").cloned();
    Json(
        app.world()
            .search(Some(&guild), channel.as_deref(), &params),
    )
    .into_response()
}

async fn note(State(app): State<App>, Path(user): Path<String>) -> Response {
    match app.world().notes.get(&user) {
        Some(note) => Json(json!({"note": note, "note_user_id": user})).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn set_note(
    State(app): State<App>,
    Path(user): Path<String>,
    Json(body): Json<Value>,
) -> StatusCode {
    let note = body["note"].as_str().unwrap_or_default().to_owned();
    app.world().notes.insert(user.clone(), note.clone());
    app.emit("USER_NOTE_UPDATE", json!({"id": user, "note": note}));
    StatusCode::NO_CONTENT
}

async fn add_recipient(
    State(app): State<App>,
    Path((channel, user)): Path<(String, String)>,
) -> StatusCode {
    let changed = app.world().add_recipient(&channel, &user);
    match changed {
        Some(channel) => {
            app.emit("CHANNEL_UPDATE", channel);
            StatusCode::NO_CONTENT
        }
        None => StatusCode::NOT_FOUND,
    }
}

async fn create_dm(State(app): State<App>, Json(body): Json<Value>) -> Response {
    let users: Vec<String> = body["recipients"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if users.len() > 1 {
        let channel = app.world().create_group(&users);
        app.emit("CHANNEL_CREATE", channel.clone());
        return Json(channel).into_response();
    }
    let user = body["recipients"][0].as_str().unwrap_or("0").to_owned();
    let (channel, created) = app.world().dm_with(&user);
    if created {
        app.emit("CHANNEL_CREATE", channel.clone());
    }
    Json(channel).into_response()
}

/// Takes a change of the account's settings: here only the order of the
/// server bar, which every session of the account is then told about.
async fn settings_proto(State(app): State<App>, Json(body): Json<Value>) -> Response {
    let Some(proto) = body["settings"].as_str() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let status = rustcord_proto::status::StatusSettings::from_settings_proto(proto);
    if rustcord_proto::folders::GuildFolders::from_settings_proto(proto).is_some() {
        app.world().settings_proto = proto.to_owned();
    } else if status.is_some_and(|status| status.is_understood()) {
        app.world().status_proto = proto.to_owned();
    } else {
        return StatusCode::BAD_REQUEST.into_response();
    }
    app.emit(
        "USER_SETTINGS_PROTO_UPDATE",
        json!({"settings": {"proto": proto, "type": 1}, "partial": true}),
    );
    Json(json!({"settings": proto})).into_response()
}

/// The order of the server bar as last saved, for scripts to look at.
async fn mock_settings_proto(State(app): State<App>) -> Response {
    let proto = app.world().settings_proto.clone();
    let folders = rustcord_proto::folders::GuildFolders::from_settings_proto(&proto);
    let folders: Vec<Value> = folders
        .iter()
        .flat_map(|f| &f.folders)
        .map(|f| {
            json!({
                "id": f.id, "name": f.name, "color": f.color,
                "guild_ids": f.guild_ids.iter().map(ToString::to_string).collect::<Vec<_>>()
            })
        })
        .collect();
    Json(json!({"proto": proto, "folders": folders})).into_response()
}

async fn guild_settings(
    State(app): State<App>,
    Path(guild): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let settings = app.world().update_settings(&guild, &body);
    app.emit("USER_GUILD_SETTINGS_UPDATE", settings.clone());
    Json(settings).into_response()
}

async fn set_nick(
    State(app): State<App>,
    Path(guild): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let nick = body["nick"].as_str().map(str::to_owned);
    let member = app.world().set_nick(&guild, nick);
    app.emit("GUILD_MEMBER_UPDATE", member.clone());
    Json(member).into_response()
}

/// Tells everyone that a member changed and how the member list looks now.
fn member_changed(app: &App, member: Value) {
    app.emit("GUILD_MEMBER_UPDATE", member);
    let list = app.world().member_list("100");
    app.emit("GUILD_MEMBER_LIST_UPDATE", list);
}

async fn edit_member(
    State(app): State<App>,
    Path((_guild, user)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    let voice = app.world().edit_voice(&user, &body);
    if let Some(state) = voice {
        app.emit("VOICE_STATE_UPDATE", state);
    }
    let member = app.world().edit_member(&user, &body);
    member_changed(&app, member.clone());
    Json(member).into_response()
}

async fn add_role(
    State(app): State<App>,
    Path((_guild, user, role)): Path<(String, String, String)>,
) -> StatusCode {
    let member = app.world().set_role(&user, &role, true);
    member_changed(&app, member);
    StatusCode::NO_CONTENT
}

async fn remove_role(
    State(app): State<App>,
    Path((_guild, user, role)): Path<(String, String, String)>,
) -> StatusCode {
    let member = app.world().set_role(&user, &role, false);
    member_changed(&app, member);
    StatusCode::NO_CONTENT
}

async fn bans(State(app): State<App>) -> Response {
    Json(app.world().bans()).into_response()
}

async fn audit_log(State(app): State<App>) -> Response {
    Json(app.world().audit_log()).into_response()
}

async fn unban(State(app): State<App>, Path((_guild, user)): Path<(String, String)>) -> StatusCode {
    let mut world = app.world();
    world.unban(&user);
    world.log(23, Some(&user));
    StatusCode::NO_CONTENT
}

async fn ban_member(state: State<App>, path: Path<(String, String)>) -> StatusCode {
    {
        let mut world = state.world();
        world.ban(&path.1);
        world.log(22, Some(&path.1));
    }
    remove_member(state, path).await
}

async fn set_overwrite(
    State(app): State<App>,
    Path((channel, target)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> StatusCode {
    let edited = {
        let mut world = app.world();
        world.log(14, Some(&channel));
        world.set_overwrite(&channel, &target, Some(&body))
    };
    if let Some(channel) = edited {
        app.emit("CHANNEL_UPDATE", channel);
    }
    StatusCode::NO_CONTENT
}

async fn delete_overwrite(
    State(app): State<App>,
    Path((channel, target)): Path<(String, String)>,
) -> StatusCode {
    let edited = {
        let mut world = app.world();
        world.log(15, Some(&channel));
        world.set_overwrite(&channel, &target, None)
    };
    if let Some(channel) = edited {
        app.emit("CHANNEL_UPDATE", channel);
    }
    StatusCode::NO_CONTENT
}

/// Kicks (or, after a ban was noted, bans): either way the member is gone.
async fn remove_member(
    State(app): State<App>,
    Path((guild, user)): Path<(String, String)>,
) -> StatusCode {
    app.world().remove_member(&user);
    app.emit(
        "GUILD_MEMBER_REMOVE",
        json!({"guild_id": guild, "user": {"id": user}}),
    );
    let list = app.world().member_list("100");
    app.emit("GUILD_MEMBER_LIST_UPDATE", list);
    StatusCode::NO_CONTENT
}

/// A new server of the user's own, with the two channels of the template.
async fn create_guild(State(app): State<App>, Json(body): Json<Value>) -> Response {
    let name = body["name"].as_str().unwrap_or("New server");
    let guild = json!({
        "id": "300", "name": name, "icon": null, "owner_id": ME, "member_count": 1,
        "roles": [{"id": "300", "name": "@everyone", "permissions": "1071698660929", "position": 0}],
        "emojis": [],
        "channels": [
            {"id": "301", "type": 4, "name": "Text Channels", "position": 0},
            {"id": "302", "type": 0, "name": "general", "position": 0, "parent_id": "301"},
            {"id": "303", "type": 4, "name": "Voice Channels", "position": 1},
            {"id": "304", "type": 2, "name": "General", "position": 0, "parent_id": "303"}
        ],
        "threads": [],
        "members": [{"user": {"id": ME, "username": "mrkaffin", "global_name": "MrKaffin"}, "roles": []}]
    });
    app.emit("GUILD_CREATE", guild.clone());
    (StatusCode::CREATED, Json(guild)).into_response()
}

async fn create_role(
    State(app): State<App>,
    Path(guild): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let role = app.world().create_role(&body);
    app.emit(
        "GUILD_ROLE_CREATE",
        json!({"guild_id": guild, "role": role}),
    );
    Json(role).into_response()
}

async fn edit_role(
    State(app): State<App>,
    Path((guild, role)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    let edited = app.world().edit_role(&role, &body);
    match edited {
        Some(role) => {
            app.emit(
                "GUILD_ROLE_UPDATE",
                json!({"guild_id": guild, "role": role}),
            );
            Json(role).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn delete_role(
    State(app): State<App>,
    Path((guild, role)): Path<(String, String)>,
) -> StatusCode {
    app.world().delete_role(&role);
    app.emit(
        "GUILD_ROLE_DELETE",
        json!({"guild_id": guild, "role_id": role}),
    );
    StatusCode::NO_CONTENT
}

async fn edit_guild(
    State(app): State<App>,
    Path(_guild): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let guild = {
        let mut world = app.world();
        world.log(1, None);
        world.edit_guild(&body)
    };
    app.emit("GUILD_UPDATE", guild.clone());
    Json(guild).into_response()
}

async fn create_channel(
    State(app): State<App>,
    Path(_guild): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let channel = app.world().create_channel(&body);
    app.emit("CHANNEL_CREATE", channel.clone());
    (StatusCode::CREATED, Json(channel)).into_response()
}

async fn edit_channel(
    State(app): State<App>,
    Path(channel): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let renamed = app.world().rename_group(&channel, &body["name"]);
    if let Some(group) = renamed {
        app.emit("CHANNEL_UPDATE", group.clone());
        return Json(group).into_response();
    }
    let edited = app.world().edit_channel(&channel, &body);
    match edited {
        Some(channel) => {
            app.emit("CHANNEL_UPDATE", channel.clone());
            Json(channel).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn delete_channel(State(app): State<App>, Path(channel): Path<String>) -> Response {
    let closed = app.world().close_dm(&channel);
    if let Some(closed) = closed {
        app.emit("CHANNEL_DELETE", closed.clone());
        return Json(closed).into_response();
    }
    let deleted = app.world().delete_channel(&channel);
    match deleted {
        Some(channel) => {
            app.emit("CHANNEL_DELETE", channel.clone());
            Json(channel).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn create_invite(Path(channel): Path<String>) -> Response {
    Json(json!({"code": format!("rust{channel}"), "max_age": 604_800})).into_response()
}

async fn set_display_name(State(app): State<App>, Json(body): Json<Value>) -> Response {
    let name = body["global_name"].as_str().map(str::to_owned);
    let me = app.world().set_display_name(name);
    app.emit("USER_UPDATE", me.clone());
    Json(me).into_response()
}

async fn profile(State(app): State<App>, Path(user): Path<String>) -> Response {
    Json(app.world().profile_of(&user)).into_response()
}

async fn set_profile(State(app): State<App>, Json(body): Json<Value>) -> Response {
    Json(app.world().set_profile(&body)).into_response()
}

async fn leave_guild(State(app): State<App>, Path(guild): Path<String>) -> StatusCode {
    app.emit("GUILD_DELETE", json!({"id": guild}));
    StatusCode::NO_CONTENT
}

async fn mock_emit(State(app): State<App>, Json(body): Json<Value>) -> StatusCode {
    let name = body["t"].as_str().unwrap_or("");
    let mut d = body["d"].clone();
    if name == "MESSAGE_CREATE" {
        // Scripts only say who writes what where; fill in the rest.
        let channel = d["channel_id"].as_str().unwrap_or("").to_owned();
        let author = d["author_id"].as_str().unwrap_or("2").to_owned();
        let content = d["content"].as_str().unwrap_or("").to_owned();
        d = app
            .world()
            .create_message(&channel, &author, &content, &d, &[]);
    }
    app.emit(name, d);
    StatusCode::NO_CONTENT
}

// ----- CDN -----

/// Serves a generated picture for any path; the color depends on the path.
async fn cdn(Path(path): Path<String>, Query(params): Params) -> Response {
    let seed = path.bytes().fold(7u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte.into())
    });
    let size: u32 = params
        .get("size")
        .and_then(|s| s.parse().ok())
        .unwrap_or(128)
        .clamp(16, 512);
    let (width, height) = if path.starts_with("attachments") {
        (size * 2, size * 3 / 2)
    } else {
        (size, size)
    };
    let color = [
        (seed >> 16) as u8 | 0x40,
        (seed >> 8) as u8 | 0x40,
        seed as u8 | 0x40,
    ];
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            // A diagonal gradient so scaling and cropping are visible.
            let shade = ((x + y) * 96 / (width + height)) as u8;
            pixels.extend(color.map(|c| c.saturating_sub(shade)));
        }
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&pixels).expect("pixels");
    }
    ([(header::CONTENT_TYPE, "image/png")], bytes).into_response()
}
