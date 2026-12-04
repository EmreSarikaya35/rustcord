# Stage 1: Text Foundation — Implementation Plan

**Goal:** A native macOS client that logs in with a user token, lists servers and channels, and reads, sends, edits, deletes and replies to messages.

**Architecture:** One Cargo workspace, three crates, each knowing only the one below it. `rustcord-proto` speaks Discord (gateway, REST, models) and knows nothing about UI. `rustcord-state` is the in-memory cache that applies gateway events and emits change notifications. `rustcord-app` is the GPUI binary; it draws state and forwards user actions, and never does network I/O on the UI thread.

**Tech stack:** Rust 2024 edition, tokio, tokio-tungstenite, reqwest (rustls), serde/serde_json, GPUI via `gpui-kit` + gpui-component, keyring.

**Spec:** `docs/design.md`

## Global Constraints

- No webview, browser engine or Electron anywhere in the dependency tree.
- First target is macOS on Apple Silicon. Nothing may hard-block Windows or Linux.
- Unknown JSON fields are ignored; unknown enum values and unknown gateway events never fail deserialization or crash the app.
- The token is stored only in the OS keychain. It is never written to disk in plain text and never logged.
- Message history is not persisted to disk.
- No Discord name, logo or original artwork in the app identity.
- Transitions are instant. Only hover color, typing indicator and loading indicator animate.
- If Discord demands a captcha, stop the action and tell the user to do it in the official client.
- Automated tests never touch a real Discord account. They use recorded fixtures and in-process mock servers.
- Performance targets, measured on a release build with a ~20 server account: idle memory < 100 MB, launch to usable window < 1 s (excluding network), idle CPU < 1 %, cached channel switch < 50 ms, scrolling without dropped frames.

## Review Focus

1. A gateway payload with a field of an unexpected type inside one guild or message: the rest of READY must still load (task 2, 3).
2. Connection drops mid-session (sleep/wake, Wi-Fi change): the client resumes without duplicating or losing messages (task 4, 5).
3. HTTP 429 on send: the message is retried after `retry_after`, not dropped and not spammed (task 6).
4. A message event for a channel that is not in the cache, or an edit/delete for a message that was evicted: ignored without panic (task 7).
5. Malformed or unterminated markdown (`**bold`, nested backticks, 4000 `*` characters): renders as plain text in linear time (task 8).

## File Structure

```
Cargo.toml                          workspace
crates/rustcord-proto/src/
  lib.rs
  id.rs                             Snowflake Id
  model/{mod,user,guild,channel,message}.rs
  gateway/{mod,opcode,payload,event,session}.rs
  gateway/conn.rs                   websocket driver (task 5)
  rest/{mod,ratelimit,routes}.rs    (task 6)
  markdown.rs                       (task 8)
crates/rustcord-proto/tests/fixtures/*.json
crates/rustcord-state/src/{lib,store,messages,unread}.rs
crates/rustcord-app/src/{main,theme,auth}.rs, src/views/*.rs
```

---

### Task 0: GPUI spike (throwaway, runs on the Mac)

- [ ] Build a window with a virtualized list of 50,000 fake messages (avatar placeholder, name, timestamp, 1–5 lines of text).
- [ ] Measure memory after launch and frame pacing while scrolling.
- [ ] Decision gate: if scrolling drops frames or idle memory exceeds 100 MB, stop and raise the iced fallback with the owner. The spike code is deleted afterwards.

### Task 1: Workspace scaffold

**Files:** `Cargo.toml`, `crates/rustcord-proto/`, `crates/rustcord-state/`, `.gitignore`, `README.md`, `LICENSE` (GPL-3.0), `rustfmt.toml`, `.github/workflows/ci.yml`

- [ ] Workspace with `rustcord-proto` and `rustcord-state` as members. `rustcord-app` joins in task 10 so CI on Linux stays fast.
- [ ] CI runs `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`.
- [ ] README states what the project is, the build command, and the account-risk warning from the spec.
- [ ] Verify: `cargo test --workspace` passes with zero tests. Commit.

### Task 2: Models

**Produces:**
- `Id` — `#[serde(transparent)]` newtype over `u64`; deserializes from a JSON string or number, serializes as a string. `Id::timestamp_ms(&self) -> u64` using the Discord epoch `1420070400000`.
- `User { id, username, global_name: Option<String>, avatar: Option<String>, bot: bool }`
- `Guild { id, name, icon: Option<String>, channels: Vec<Channel>, .. }`
- `Channel { id, kind: ChannelKind, guild_id: Option<Id>, name: Option<String>, position: i32, parent_id: Option<Id>, last_message_id: Option<Id>, topic: Option<String> }`
- `ChannelKind` and `MessageKind` — integer-backed enums with an `Unknown(u16)` variant.
- `Message { id, channel_id, author: User, content, timestamp: String, edited_timestamp: Option<String>, kind: MessageKind, mentions: Vec<User>, mention_everyone: bool, referenced_message: Option<Box<Message>>, attachments: Vec<Attachment>, embeds_count: usize }`
- `lenient_vec<T>` — a `deserialize_with` helper that skips elements that fail to parse instead of failing the whole array.

**Tests (`crates/rustcord-proto/src/model/*` unit tests + `tests/fixtures`):**
- `id_parses_string_and_number`, `id_serializes_as_string`, `id_timestamp` (`175928847299117063` → `1462015105796`).
- `channel_kind_unknown_value_is_preserved` (`999` → `Unknown(999)`).
- `message_ignores_unknown_fields`, `message_missing_optional_fields`.
- `lenient_vec_skips_bad_elements` — one malformed channel in a guild does not drop the others.

- [ ] Write tests, see them fail, implement, see them pass, commit.

### Task 3: Gateway payloads and events

**Produces:**
- `Opcode` — `Dispatch=0, Heartbeat=1, Identify=2, PresenceUpdate=3, VoiceStateUpdate=4, Resume=6, Reconnect=7, RequestGuildMembers=8, InvalidSession=9, Hello=10, HeartbeatAck=11`, plus `Unknown(u8)`.
- `Incoming { op: Opcode, d: serde_json::Value, s: Option<u64>, t: Option<String> }` with `Incoming::parse(&str) -> Result<Incoming, ProtoError>`.
- `Outgoing` — `Heartbeat(Option<u64>)`, `Identify(Identify)`, `Resume { token, session_id, seq }`; `Outgoing::to_json(&self) -> String`.
- `Identify { token: String, properties: IdentifyProperties, capabilities: Option<u32>, compress: bool }`, `IdentifyProperties { os, browser, device }`.
- `Event` — `Ready(Box<Ready>)`, `Resumed`, `MessageCreate(Box<Message>)`, `MessageUpdate(Box<MessageUpdate>)`, `MessageDelete { id, channel_id }`, `ChannelCreate/Update/Delete(Channel)`, `GuildCreate(Box<Guild>)`, `GuildDelete { id }`, `MessageAck { channel_id, message_id }`, `Unknown { name: String }`.
- `Event::from_dispatch(name: &str, d: Value) -> Event` — never fails; a known event whose body does not parse becomes `Unknown`.
- `Ready { session_id, resume_gateway_url, user: User, guilds: Vec<Guild> (lenient), private_channels: Vec<Channel> (lenient), read_state: Vec<ReadState> (accepts both the bare array and the `{entries: [...]}` form) }`.
- `MessageUpdate` — every field except `id` and `channel_id` optional (partial update).

**Tests:** `hello_parses_heartbeat_interval`, `identify_serializes_expected_shape`, `heartbeat_serializes_null_seq`, `dispatch_message_create`, `dispatch_unknown_event_name`, `dispatch_known_event_bad_body_is_unknown`, `ready_user_account_fixture` (fixture with extra user-only keys and one malformed guild), `read_state_both_shapes`, `unknown_opcode`.

### Task 4: Gateway session state machine (no I/O)

**Produces** `gateway::session::Session`, a pure state machine:
- `Session::new(identify: Identify) -> Session`
- `fn on_frame(&mut self, now: Instant, frame: Incoming) -> Vec<Action>`
- `fn on_tick(&mut self, now: Instant) -> Vec<Action>`
- `fn on_closed(&mut self, code: Option<u16>) -> Vec<Action>`
- `Action` — `Send(Outgoing)`, `Emit(Event)`, `Reconnect { resume: bool, url: Option<String> }`, `Fatal(FatalReason)`, `WakeAt(Instant)`.
- First heartbeat is sent after `interval * jitter` where jitter is injected (`Session::with_jitter(f64)`), later ones every `interval`.
- A heartbeat that is not acked before the next one is due yields `Reconnect { resume: true }`.
- Close codes `4004` (auth failed), `4010`–`4014` are `Fatal`; `4007`, `4009` and `InvalidSession(false)` reconnect with `resume: false`; everything else resumes.

**Tests:** `hello_triggers_identify`, `hello_after_ready_triggers_resume`, `heartbeat_schedule`, `missed_ack_reconnects`, `server_heartbeat_request_answered_immediately`, `seq_tracked_and_sent_in_heartbeat`, `invalid_session_not_resumable_reidentifies`, `close_4004_is_fatal`, `dispatch_emits_event`, `replayed_events_after_resume_are_emitted_once_in_order`.

### Task 5: Gateway websocket driver

- [ ] `gateway::conn::connect(identify, url) -> (mpsc::Receiver<GatewayUpdate>, GatewayHandle)`; `GatewayUpdate` is `Event(Event) | Status(ConnStatus)`, `ConnStatus` is `Connecting | Connected | Reconnecting { attempt } | Failed(FatalReason)`.
- [ ] Reconnect backoff: 1 s, 2 s, 4 s … capped at 60 s, with jitter; resets on `Ready`/`Resumed`.
- [ ] Tests use an in-process tokio-tungstenite server: `connects_and_identifies`, `resumes_after_server_drop`, `backoff_grows_and_caps`, `fatal_close_stops_reconnecting`.

### Task 6: REST client

- [ ] `rest::Client::new(token, base_url)`; methods `get_messages(channel, before: Option<Id>, limit: u8)`, `send_message(channel, CreateMessage { content, nonce, reply_to: Option<Id> })`, `edit_message`, `delete_message`, `ack_message`.
- [ ] Per-route rate limiting from `X-RateLimit-*` headers; on 429 wait `retry_after` and retry at most 3 times; global limit pauses every route.
- [ ] `RestError` distinguishes `Unauthorized`, `Forbidden`, `NotFound`, `CaptchaRequired`, `RateLimited`, `Http(status)`, `Network`.
- [ ] Tests against a mock HTTP server: `sends_authorization_header`, `get_messages_before_cursor`, `retries_after_429`, `gives_up_after_three_429s`, `captcha_response_maps_to_error`, `token_never_in_debug_output`.

### Task 7: State store

- [ ] `Store::apply(&mut self, event: &Event) -> Vec<Change>`; `Change` is `GuildsChanged | ChannelsChanged(Id) | MessagesChanged(Id) | UnreadChanged(Id) | SelfChanged`.
- [ ] Per-channel message buffer capped at `MAX_MESSAGES_PER_CHANNEL = 200`, ordered by id; older pages loaded on scroll are evicted from the far end.
- [ ] Unread: a channel is unread when `last_message_id > read_state.last_message_id`; mention count from `read_state.mention_count` plus live mentions of the current user.
- [ ] Tests: `ready_populates_guilds_sorted_by_position`, `message_create_appends_in_order`, `duplicate_message_ignored`, `buffer_evicts_oldest`, `update_for_evicted_message_ignored`, `message_for_unknown_channel_ignored`, `unread_set_and_cleared_by_ack`, `prepend_older_page`.

### Task 8: Markdown

- [ ] `markdown::parse(&str) -> Vec<Node>`; `Node` covers text, bold, italic, underline, strikethrough, inline code, code block (with language), spoiler, block quote, link, user/channel/role mention, custom emoji (`<:name:id>`, `<a:name:id>`).
- [ ] Unterminated markers are literal text. Parsing is linear in input length.
- [ ] Tests: one per node type, plus `unterminated_bold_is_text`, `code_suppresses_inner_markup`, `nested_bold_italic`, `pathological_input_is_fast` (100 kB of `*` under 50 ms).

### Tasks 9–15: App (need the Mac to build and view)

9. **Token storage** — `auth::{load_token, save_token, clear_token}` on the `keyring` crate, service name `rustcord`.
10. **App shell** — GPUI window, login view (token field, error text), three-column layout with the member column hidden, dark theme constants in `theme.rs`. A background tokio runtime owns the gateway and REST client; the UI receives `Change`s over a channel.
11. **Server bar and channel list** — icons with initials fallback, categories collapsed/expanded, unread dot and mention badge.
12. **Message list** — virtualized, grouped by author within 7 minutes, loads older pages when scrolled near the top, keeps scroll position on prepend. Image cache (memory-bounded, decoded at display size, disk cache capped) for avatars, server icons and custom emoji. Attachments, embeds and stickers render as a one-line placeholder with file name or link.
13. **Composer** — multiline input, Enter sends, Shift+Enter newline, Up edits last own message, reply bar, optimistic send with nonce reconciliation and a failed state with retry.
14. **Unread, shortcuts, connection banner** — Alt+Up/Down channel switch, Esc marks read, banner for `Reconnecting`.
15. **Measure and document** — record the performance targets on a release build; update the README.
