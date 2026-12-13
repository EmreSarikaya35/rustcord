# rustcord

Website and downloads: https://emresarikaya35.github.io/rustcord/

A fast, native Discord client written in Rust. No Electron, no browser engine.

rustcord aims to be a daily-driver replacement for the official desktop app that
starts instantly, stays under 100 MB of memory when idle and scrolls without
dropping frames. The interface follows the familiar four-column layout with far
fewer animations.

> **Status:** early development. Text chat is feature-complete enough for daily
> use. Voice, cameras and screen sharing are implemented, including
> end-to-end encryption, but have only been tested against the bundled mock
> server so far.

## Warning

rustcord logs in with a regular user account. Third-party clients are against
Discord's Terms of Service and using one can get your account suspended or
terminated. Use it at your own risk.

No client of this kind can make that risk go away. What rustcord does is
keep away from the things that get accounts noticed:

- **It only does what you do.** Nothing is sent, joined, added or read on
  its own. There is no auto-reply, no bulk action and no background polling.
  The one exception is the listening status (Settings, Activity Privacy):
  when the song on this computer changes, the status is updated, at most
  once every 20 seconds. It can be switched off.
- **It waits when Discord says wait.** Rate limits are honoured, bursts of
  requests are spread out, a failed request is retried a few times at most,
  and after repeated refusals the app stops asking instead of trying harder.
- **It reconnects politely.** A dropped connection is resumed where possible,
  with growing pauses between tries.
- **It does not get around captchas.** When Discord asks for one, the action
  is refused and you are pointed to the official app.
- **Risky habits are slowed down.** Friend requests, new conversations and
  failed login tries are limited, since many of those in a row are what
  Discord's spam detection looks for.
- **Plugins cannot act for you.** A plugin cannot send messages or call
  Discord. The one built-in plugin that adds risk (FakeNitro) says so.

What you can do yourself:

- Try rustcord with a spare account before your main one.
- Log in with the QR code rather than with your password.
- Leave FakeNitro off if the account matters to you.
- Do not use the same account for mass invites, mass messages or self-bots
  anywhere else.

rustcord is not affiliated with, endorsed by or associated with Discord Inc.

## Roadmap

1. **Text foundation** — login, servers and channels, reading and writing messages
2. **Daily use** — DMs, attachments, embeds, reactions, notifications, search
3. **Voice** — voice channels and calls, including end-to-end encryption
4. **Video** — camera and screen sharing

See [docs/design.md](docs/design.md) for the design and
[docs/plans](docs/plans) for implementation plans.

## Building

You need a recent stable Rust (1.100 or newer; run `rustup update stable`).
On macOS you also need Xcode. If the build stops with an error that mentions
`metal`, install the full Xcode app and select it:

```sh
sudo xcode-select -s /Applications/Xcode.app
```

Build and run the app:

```sh
cargo run --release -p rustcord-app
```

Try the interface without an account, against the bundled fake server:

```sh
cargo run -p rustcord-mock -- 4100 &
RUSTCORD_API_URL=http://127.0.0.1:4100/api/v9 \
RUSTCORD_GATEWAY_URL=ws://127.0.0.1:4100 \
RUSTCORD_CDN_URL=http://127.0.0.1:4100/cdn \
RUSTCORD_TOKEN=mock-token \
cargo run --release -p rustcord-app
```

Run the scrolling benchmark (50,000 messages in one list):

```sh
cargo run --release -p rustcord-app --example scroll_spike
```

Run all tests:

```sh
cargo test --workspace
```

The `RUSTCORD_*_URL` overrides are only honoured for TLS addresses or the
local machine; anything else is ignored and noted in the log.

The first target platform is macOS on Apple Silicon. The app also builds on
Linux, which needs the development packages for xkbcommon, Wayland, XCB,
Vulkan, fontconfig and ALSA, plus EGL, GBM, PipeWire, D-Bus, XRandR and
libclang for camera and screen capture (not needed with
`--no-default-features`).

## What works

- Logging in with email and password (including authenticator codes) or with
  an account token; the token is kept in the system
  credential store (on macOS in a file only you can read, so the Keychain does
  not ask on every launch)
- Servers with icons, unread markers and mention counts
- Channel lists that respect permissions, with categories, threads and the
  people in each voice channel
- Direct messages, group chats and the friends page with presence
- Messages with avatars, role colors, replies, pictures, files, link previews,
  stickers, reactions and custom emoji
- Markdown: bold, italic, underline, strikethrough, code, quotes, spoilers,
  links and mentions of people, roles and channels
- Sending, replying, editing, deleting, pinning, uploading files
- Completion for `@people`, `#channels` and `:emoji:` while typing
- Typing indicators, member list, pinned messages, search, jump to message
- Quick switcher (`Ctrl`/`Cmd`+`K`), profile cards, status, mute, mark as read
- Desktop notifications for mentions and direct messages
- Sounds for muting, deafening, joining and leaving a call, people coming
  and going, and ringing calls; made by the app itself, and they can be
  turned off
- Voice channels and private calls: Opus audio, voice activity detection,
  mute and deafen, speaking indicators, choice of microphone and speakers,
  end-to-end encryption (DAVE), recovery from dropped connections
- Automatic reconnection
- Login by QR code, scanned with the Discord app on a phone: no password
  and no captcha on this side
- English and Turkish interface, chosen from the system language or in the
  settings (texts live in `crates/rustcord-app/src/lang/`)
- Nitro, Shop and Quests entries that open the official pages in the browser
- Settings in the manner of the official client: Discord's four themes (light,
  ash, dark, onyx), compact messages, chat font size, 12-hour clock, role colors,
  underlined links, hiding pictures, link previews and reactions, always
  showing spoilers, notification text, input mode, microphone and speaker
  volume, stream quality, developer mode
- Notification settings per server and per channel (all messages, only
  mentions, nothing, suppressing `@everyone` and role mentions), your
  nickname in a server, your display name, pronouns and "about me"
- Managing a server, for those with the permission (right-click a channel,
  a category, the server or a member): creating, editing and deleting
  channels and categories (name, topic, slow mode, age restriction, user
  limit), what each role may do in a channel, invite links, the server's
  name and icon, creating, editing and deleting roles (name, color,
  permissions), giving and taking roles, nicknames of others, timeouts,
  kicking and banning, the ban list with unbanning, the audit log
- Creating a server (the plus under the servers), slow mode shown and
  counted down at the message box, the message box locked while you are
  timed out

- "Listening to Spotify" on profiles with the cover, song, artist, album
  and a moving progress bar, as Discord shows it for a linked Spotify account
- Sharing what you listen to in Apple Music or YouTube Music, with no account
  linked: the players on this computer are asked (macOS: the Music app and
  music.youtube.com in Safari or a Chromium browser; Windows: the Apple Music
  app through the system media controls; Linux: MPRIS through `playerctl`;
  everywhere: the YouTube Music desktop app by th-ch with its API server
  plugin), and the song is shown as "Listening to Apple Music" or "Listening
  to YouTube Music" to everyone who sees your status

- Cameras and screen sharing: watch the others' cameras and shared screens,
  turn on your own camera, share your screen (H.264)

Not there yet: sound of a shared screen when sharing your own, choosing a
single window or a second monitor to share, animated pictures (the first
frame is shown), forum channels, slash commands, joining a server
by invite code.

## Shortcuts

| Keys | Action |
| --- | --- |
| `Ctrl`/`Cmd`+`K` | Quick switcher |
| `Ctrl`/`Cmd`+`F` | Search |
| `Ctrl`/`Cmd`+`Shift`+`M` | Mute or unmute the microphone (can be changed) |
| `Ctrl`/`Cmd`+`Shift`+`D` | Deafen or undeafen (can be changed) |
| `Enter` / `Shift`+`Enter` | Send / new line |
| `Up` in an empty box | Edit your last message |
| `Tab` or `Enter` | Accept a completion |
| `Escape` | Close, cancel, or mark the channel read |

Settings → Keybinds assigns your own keys to mute, deafen, push to talk,
push to mute, camera, screen share, leaving a call and answering or ignoring
one. A single key is enough, with or without modifiers, and so is the middle
mouse button (on macOS the side buttons too). Shortcuts recorded there also
work while another window is in front, and the key still reaches that
window. macOS asks for the Input Monitoring permission for this; on Linux it
needs X11. Assigning a push to talk key makes the microphone send only while
it is held.

## Voice

Click a voice channel to join it; click it again, or the strip above your
name, to see the call: a tile for everyone in it, with their camera when it
is on. A shared screen has a tile of its own with a Watch Stream button.
Click a tile to show it large. The round buttons under the tiles turn your
microphone, sound, camera and screen share on and off; the speech bubble at
the top right opens the channel's chat. The phone
button in a direct message starts a call or joins the one going on. The strip
above your name shows the connection, the round trip to the voice server and
a lock while the call is end-to-end encrypted. Microphone, speakers, output
volume and microphone sensitivity are under Settings, Voice & Audio.

The microphone transmits on voice activity. If the start of your sentences
is cut off, lower the sensitivity threshold.

On macOS the first call asks for microphone access, the first use of the
camera for camera access and the first screen share for screen recording.
When rustcord is started from a terminal, the permissions belong to the
terminal application: allow them under System Settings, Privacy & Security
(Microphone, Camera, Screen & System Audio Recording). Screen recording only
takes effect after the terminal is restarted.

Others' cameras are only received while the call is on screen, so a call in
the background costs no more than its audio. Your camera is sent at up to
720p and 30 pictures a second, your screen at up to 720p and 15.

Video uses OpenH264, which cargo builds from source; nothing has to be
installed for it. If the camera or screen capture library does not build on
your system, leave it out and keep everything else:

```sh
cargo run --release -p rustcord-app --no-default-features --features screen-share
cargo run --release -p rustcord-app --no-default-features --features camera
cargo run --release -p rustcord-app --no-default-features
```

## Troubleshooting

Protocol problems are written to `rustcord.log` in the local data directory
(`~/Library/Application Support/rustcord` on macOS, `~/.local/share/rustcord`
on Linux). The log holds event names and parse errors only, never message
contents or credentials. Preferences live in `settings.json` in the
configuration directory.

## Layout

| Crate | Purpose |
| --- | --- |
| `rustcord-proto` | Gateway, REST and data models. No UI dependencies. |
| `rustcord-state` | In-memory cache that applies gateway events. |
| `rustcord-voice` | Voice connections: signaling, encrypted media, Opus, audio devices. |
| `rustcord-app` | The GPUI application. |
| `rustcord-mock` | A fake Discord server for development and testing. |

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
