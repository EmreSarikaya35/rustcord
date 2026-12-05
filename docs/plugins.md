# Plugins

rustcord has two kinds of plugins. Both are found in **Settings → Plugins**, and every plugin starts switched off.

## Built-in plugins

| Plugin | What it does |
| --- | --- |
| MessageLogger | Keeps deleted messages on screen in red and shows what edited messages said before. It works only for messages that were on screen while the app was open; nothing is saved to disk. |
| ShowHiddenChannels | Lists channels you have no permission to see, with a lock. Clicking one shows its name and topic. You still cannot read its messages. |
| FakeNitro | Sends custom emoji you could only use with Nitro (animated, or from another server) as a link to the emoji picture. Also opens 1080p, 1440p, source resolution and 60 FPS for screen sharing (Settings → Voice & Video). |

## Your own plugins

A plugin is a single text file ending in `.rhai`, written in [Rhai](https://rhai.rs/book/), a small scripting language that looks like JavaScript.

- **Install:** Settings → Plugins → *Install from file*, then switch it on.
- **Share:** send the `.rhai` file to someone. That file is the whole plugin.
- **Remove:** the *Remove* button next to it.

Installed plugins live in the `plugins` folder next to `settings.json`. A file changed there is read again when the app starts.

### The sandbox

A plugin can only do what is listed on this page. It cannot read or write files, open network connections, load other scripts, start programs or see the account's token. Each call into a plugin is stopped after a fixed amount of work, so an endless loop cannot freeze the app. A plugin that fails is stopped, and the reason is shown next to it in the settings.

### The header

The comment lines at the top describe the plugin:

```rhai
// @name Shrug
// @author you
// @version 1.0
// @description One line about what it does.
```

### Functions the app calls

Define the ones you need.

**`fn on_send(text, place)`** runs before a message you wrote is sent.

- `text` is the message. `place.channel_id` and `place.guild_id` say where it goes (`guild_id` is `()` in direct messages).
- Return a text to send that instead.
- Return `""` to stop the message from being sent.
- Return nothing to leave it as it is.

**`fn on_message(message)`** runs for every message that arrives while the plugin is on. `message` has:

| Field | Meaning |
| --- | --- |
| `id`, `channel_id`, `guild_id` | Ids as text; `guild_id` is `()` in direct messages |
| `author`, `author_id` | Display name and id of the writer |
| `content` | The text |
| `own` | `true` when you wrote it |

### Functions a plugin may call

| Function | What it does |
| --- | --- |
| `notice(text)` | Shows a line above the message box |
| `log(text)` | Writes a line to rustcord's log file (`print` does the same) |
| `set(key, value)` | Remembers a value until the app closes (up to 256 per plugin) |
| `get(key)` | Reads it back; `()` when there is none |

Functions in Rhai cannot see variables written outside them. Use `const` values with `global::NAME`, or `set`/`get`. Code written outside functions runs again before every call, so keep only constants there.

### Examples

Two ready plugins are in [`examples/plugins`](../examples/plugins):

- `shrug.rhai`: `/shrug` and `/upper` at the start of a message.
- `keyword-alert.rhai`: a notice when a message contains one of your words.

```rhai
// @name Shout
// @version 1.0
// @description Sends everything in capitals.

fn on_send(text, place) {
    text.to_upper()
}
```

### Limits

- One call may do about 200,000 steps; longer runs are stopped.
- A script file may be up to 256 KB.
- Plugins cannot change how the app looks yet. They work on outgoing and arriving messages.
