# rustcord

A fast, native Discord client written in Rust. No Electron, no browser engine.

rustcord aims to be a daily-driver replacement for the official desktop app that
starts instantly, stays under 100 MB of memory when idle and scrolls without
dropping frames. The interface follows the familiar four-column layout with far
fewer animations.

> **Status:** early development. Text chat works in a first, rough form.

## Warning

rustcord logs in with a regular user account. Third-party clients are against
Discord's Terms of Service and using one can get your account suspended or
terminated. Use it at your own risk.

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

Try the interface with made-up data and no network or account:

```sh
cargo run --release -p rustcord-app -- --demo
```

Run the scrolling benchmark (50,000 messages in one list):

```sh
cargo run --release -p rustcord-app --example scroll_spike
```

Run the tests of the protocol and state layers:

```sh
cargo test
```

The first target platform is macOS on Apple Silicon. The app also builds on
Linux, which needs the development packages for xkbcommon, Wayland, XCB,
Vulkan, fontconfig and ALSA.

## What works

- Logging in with an account token (kept in memory only for now)
- Server list, channel list with categories, direct messages
- Reading messages, loading older ones while scrolling up
- Sending messages
- Unread markers and mention counts; opening a channel marks it read
- Bold, italic, underline, strikethrough, code, quotes, links and mentions
- Automatic reconnection

Not there yet: avatars and images (initials are shown instead), editing and
deleting from the interface, replies, emoji pictures, saving the token in the
keychain, channel permissions (channels you cannot read are listed and show an
error when opened), voice and video.

## Layout

| Crate | Purpose |
| --- | --- |
| `rustcord-proto` | Gateway, REST and data models. No UI dependencies. |
| `rustcord-state` | In-memory cache that applies gateway events. |
| `rustcord-app` | The GPUI application. |

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
