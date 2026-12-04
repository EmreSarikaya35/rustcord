# rustcord design

## Intent

A native desktop Discord client for daily use with one's own account, written
entirely in Rust, with no Electron and no browser engine. The interface is
nearly identical to Discord's, with far fewer animations. Rust was chosen for
performance: much less memory and CPU than the official app, and a much faster
start.

## Goals

- Complete enough to replace the official app day to day: servers, channels,
  DMs, media, notifications, voice and video.
- Someone who knows Discord's layout can use it without learning anything.
- Measurable performance advantage (see below).
- A clean open-source project others can build and use.

**Non-goals:** bot accounts, mobile, plugin or theme systems, unlocking paid
features, automation tools such as bulk messaging.

**Anti-goals:** embedding any web view; using as many resources as the official
app when idle; a message list that stutters while scrolling; using Discord's
name or logo as the app's identity.

## Constraints

- **Platform:** macOS on Apple Silicon first. Code must not block Windows or
  Linux, but they are not tested in the first four stages.
- **Account risk:** third-party clients on user accounts violate Discord's
  Terms of Service. The README says so plainly.
- **Branding:** own name and icon. Layout and color scheme may be similar.
- **Undocumented API:** user-account endpoints are undocumented and change
  without notice. Unknown fields and events must never crash the app.
- **GPUI is pre-1.0:** its version is pinned and upgraded deliberately.

## Approaches

| Option | For | Against | Outcome |
| --- | --- | --- | --- |
| GPUI | Built to draw long lists on the GPU; most mature on macOS | Pre-1.0, thin documentation | Chosen |
| iced | Pure Rust, mature, well documented | Not ahead of GPUI on long lists | Fallback |
| egui | Fastest start | Weak text layout and polish | Rejected |
| Tauri | Easy UI with web tech | Uses the system web view | Rejected |

The protocol layer is independent of the UI, so falling back to iced would
only affect the UI crate.

## Architecture

Three layers; each knows only the one below.

1. **Protocol** (`rustcord-proto`): gateway WebSocket, HTTP, data models,
   reconnection and rate limiting. Written from scratch because existing Rust
   libraries target bot accounts. Testable on its own.
2. **State** (`rustcord-state`): in-memory cache of servers, channels,
   messages, users and unread state. Applies protocol events and tells the UI
   what changed. Messages are bounded per channel.
3. **UI** (`rustcord-app`, GPUI): draws state and forwards user actions. Never
   waits on the network.

**Login:** stage 1 takes a pasted account token, stored in the OS keychain and
never written to disk in plain text. QR login comes in stage 2. No
email/password login.

**Local storage:** a small settings file and a size-capped disk cache for
images. Message history is not written to disk.

**Connection behavior:** the client sends only what the connection needs to
work. If Discord asks for a captcha, the client stops the action and asks the
user to complete it in the official client.

**Voice and video:** Discord requires end-to-end encryption (DAVE) on all calls
since 2026, so stage 3 includes DAVE support. It is the riskiest part of the
project.

## Interface

Discord's four-column layout, dark theme by default: server icons with the DM
button on top; channel list with the user panel below; messages and composer;
a collapsible member list. Keyboard shortcuts match Discord's. Transitions are
instant; only hover color, the typing indicator and the loading indicator
animate. Animated GIFs and stickers play only while visible.

## Performance targets

Measured on a release build with an account in about 20 mid-sized servers.

| Metric | Target |
| --- | --- |
| Idle memory | < 100 MB |
| Launch to usable window | < 1 s, excluding network |
| Idle CPU | < 1 % |
| Message list scrolling | Display refresh rate, no dropped frames |
| Switching to a cached channel | < 50 ms |

## Stages

1. **Text foundation.** Token login, server and channel list, reading history
   with load-on-scroll, send/edit/delete, replies, mentions (display only),
   basic Markdown, unread indicators, automatic reconnection. Avatars, server
   icons and custom emoji are drawn; attachments, embeds and stickers appear as
   one-line placeholders. The member list is hidden.
2. **Daily use.** DMs and group chats, images and files, link previews, emoji
   and reactions, stickers and GIFs, member list, typing indicator, system
   notifications, search, threads, QR login, quick switcher, mention
   autocomplete, settings.
3. **Voice.** Voice channels and DM calls, device selection, mute and deafen,
   push-to-talk, per-user volume, DAVE.
4. **Video.** Camera, screen share sending and viewing.

## Testing

The protocol layer is tested with recorded fixtures and in-process mock
servers, so automated tests never touch a real account. UI and performance
measurements run on a Mac. Live testing uses a secondary account.
