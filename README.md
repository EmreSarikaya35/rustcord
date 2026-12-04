# rustcord

A fast, native Discord client written in Rust. No Electron, no browser engine.

rustcord aims to be a daily-driver replacement for the official desktop app that
starts instantly, stays under 100 MB of memory when idle and scrolls without
dropping frames. The interface follows the familiar four-column layout with far
fewer animations.

> **Status:** early development. The protocol and state layers are in place; the
> application window is not built yet.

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

```sh
cargo test --workspace
```

The first target platform is macOS on Apple Silicon.

## Layout

| Crate | Purpose |
| --- | --- |
| `rustcord-proto` | Gateway, REST and data models. No UI dependencies. |
| `rustcord-state` | In-memory cache that applies gateway events. |
| `rustcord-app` | The GPUI application (not yet added). |

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
