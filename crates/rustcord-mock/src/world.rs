//! The made-up account, servers and conversations the mock server serves.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

pub const TOKEN: &str = "mock-token";
pub const ME: &str = "1";

const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;

const NAMES: [(&str, &str); 11] = [
    ("2", "Ada"),
    ("3", "Linus"),
    ("4", "Grace"),
    ("5", "Dennis"),
    ("6", "Barbara"),
    ("7", "Ken"),
    ("8", "Margaret"),
    ("9", "Bjarne"),
    ("10", "Guido"),
    ("11", "Anders"),
    ("12", "Yukihiro"),
];

const LINES: [&str; 12] = [
    "Has anyone tried the new borrow checker diagnostics?",
    "I think the **trait solver** rewrite fixes that.",
    "`cargo build --release` takes forever on my laptop 😅",
    "Look at this: https://doc.rust-lang.org/book/",
    "> zero-cost abstractions\nstill my favorite phrase",
    "```rust\nfn main() {\n    println!(\"hello\");\n}\n```",
    "lol",
    "Can someone review my PR when they have a minute?",
    "||spoiler: it was a lifetime issue||",
    "Shipping it on Friday, what could go wrong",
    "~~never mind~~ found it, the cache was stale",
    "Anyone up for voice later tonight?",
];

pub struct World {
    base: String,
    counter: u64,
    /// Messages per channel, oldest first.
    messages: HashMap<String, Vec<Value>>,
    dms: Vec<Value>,
    /// The account's settings as the official client keeps them: base64
    /// protobuf that holds the order of the server bar.
    pub settings_proto: String,
    /// The account's status and custom status, as settings.
    pub status_proto: String,
    /// Who is in the voice channels of the first server.
    pub voice: Vec<Value>,
    /// Private notes about people, by their id.
    pub notes: HashMap<String, String>,
    settings: HashMap<String, Value>,
    /// The user's own nickname, display name, "about me" and pronouns.
    nick: Option<String>,
    display_name: Option<String>,
    profile: (String, String),
    /// What managing the first server changed: channels by id (`Null` for a
    /// deleted one), added channels, members by id (`Null` once kicked or
    /// banned) and the server's name.
    channel_edits: HashMap<String, Value>,
    added_channels: Vec<Value>,
    member_edits: HashMap<String, Value>,
    removed: HashSet<String>,
    guild_name: String,
    /// The roles of the first server.
    roles: Vec<Value>,
    /// Who is banned from it, with the reason, and what its audit log says,
    /// newest first.
    bans: Vec<Value>,
    audit: Vec<Value>,
    has_icon: bool,
}

fn user(id: &str) -> Value {
    if id == ME {
        return json!({"id": ME, "username": "mrkaffin", "global_name": "MrKaffin", "avatar": "me", "discriminator": "0"});
    }
    let name = NAMES
        .iter()
        .find(|(uid, _)| *uid == id)
        .map_or("Someone", |(_, name)| name);
    // Odd users have no avatar so the fallback initials are exercised too.
    let avatar = if id.parse::<u64>().unwrap_or(0) % 2 == 0 {
        json!(format!("a{id}"))
    } else {
        Value::Null
    };
    json!({"id": id, "username": name.to_lowercase(), "global_name": name, "avatar": avatar, "discriminator": "0",
        "bot": id == "12"})
}

/// What Linus listens to: the activity Discord shows for a linked Spotify
/// account, a minute into the song.
fn spotify() -> Value {
    let start = now_ms() - 63_000;
    json!({
        "id": "spotify:1", "name": "Spotify", "type": 2, "flags": 48,
        "details": "Blinding Lights", "state": "The Weeknd",
        "sync_id": "0VjIjW4GlUZAMYd2vXMi3b", "party": {"id": "spotify:3"},
        "timestamps": {"start": start, "end": start + 200_000},
        "assets": {"large_image": "spotify:ab67616d0000b2738863bc11d2aa12b54f5aeb36", "large_text": "After Hours"}
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn timestamp(ms: u64) -> String {
    // ISO 8601 in UTC without pulling in a date library.
    let secs = ms / 1000;
    let days = secs / 86_400;
    let (mut year, mut rest) = (1970u64, days);
    loop {
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let len = if leap { 366 } else { 365 };
        if rest < len {
            break;
        }
        rest -= len;
        year += 1;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 0;
    while rest >= months[month] {
        rest -= months[month];
        month += 1;
    }
    format!(
        "{year:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}000+00:00",
        month + 1,
        rest + 1,
        secs % 86_400 / 3600,
        secs % 3600 / 60,
        secs % 60,
        ms % 1000
    )
}

impl World {
    pub fn new(base: &str) -> Self {
        let mut world = Self {
            base: base.to_owned(),
            counter: 0,
            messages: HashMap::new(),
            // The first server, a folder of three, one more server. The
            // server 600 is not named: it was joined after the last sort.
            settings_proto: {
                use rustcord_proto::Id;
                use rustcord_proto::folders::{GuildFolder, GuildFolders};
                GuildFolders::new(vec![
                    GuildFolder::single(Id(100)),
                    GuildFolder::folder(
                        4_021_337,
                        Some("Games".into()),
                        Some(0x00F4_7B67),
                        vec![Id(200), Id(300), Id(400)],
                    ),
                    GuildFolder::single(Id(500)),
                ])
                .to_settings_proto()
            },
            status_proto: {
                let mut status = rustcord_proto::status::StatusSettings::default();
                status.status = Some("online".into());
                status.to_settings_proto()
            },
            notes: HashMap::new(),
            voice: vec![
                json!({"user_id": "5", "channel_id": "121", "session_id": "v5", "self_mute": false, "self_deaf": false,
                    "self_video": true, "mute": false, "deaf": false}),
                json!({"user_id": "6", "channel_id": "121", "session_id": "v6", "self_mute": true, "self_deaf": false,
                    "self_stream": true, "mute": false, "deaf": false}),
            ],
            dms: vec![
                json!({"id": "50", "type": 1, "recipient_ids": ["2"], "last_message_id": null}),
                json!({"id": "51", "type": 1, "recipient_ids": ["3"], "last_message_id": null}),
                json!({"id": "52", "type": 3, "name": "Weekend plans", "recipient_ids": ["4", "5", "6"],
                    "owner_id": ME, "last_message_id": null}),
            ],
            settings: HashMap::new(),
            nick: None,
            display_name: Some("MrKaffin".to_owned()),
            profile: ("Writes Rust at night.".to_owned(), String::new()),
            channel_edits: HashMap::new(),
            added_channels: Vec::new(),
            member_edits: HashMap::new(),
            removed: HashSet::new(),
            bans: vec![
                json!({"user": {"id": "30", "username": "freenitro", "global_name": "Free Nitro"}, "reason": "Scam links"}),
                json!({"user": {"id": "31", "username": "loud_larry", "global_name": null}, "reason": null}),
            ],
            audit: Vec::new(),
            has_icon: true,
            guild_name: "Rustaceans".to_owned(),
            roles: match json!([
                {"id": "100", "name": "@everyone", "permissions": "1071698660929", "position": 0, "color": 0, "hoist": false},
                // Moderators may manage channels, the server, roles, nicknames and members.
                {"id": "7", "name": "Moderators", "permissions": "1099943649463", "position": 3, "color": 0x00e6_7e22, "hoist": true},
                {"id": "8", "name": "Contributors", "permissions": "0", "position": 2, "color": 0x003b_a55d, "hoist": true},
                {"id": "13", "name": "Helpers", "permissions": "0", "position": 1, "color": 0x0034_98db, "hoist": false},
                {"id": "14", "name": "Build bot", "permissions": "0", "position": 1, "color": 0, "hoist": false, "managed": true}
            ]) {
                Value::Array(roles) => roles,
                _ => Vec::new(),
            },
        };
        world.settings.insert(
            "200".into(),
            json!({"guild_id": "200", "muted": false, "message_notifications": 1, "suppress_everyone": false,
                "suppress_roles": false, "channel_overrides": [{"channel_id": "203", "muted": true}], "version": 1}),
        );
        // History: one message every few minutes going back from now.
        let now = now_ms();
        for (channel, count) in [
            ("101", 400),
            ("102", 30),
            ("106", 8),
            ("201", 60),
            ("50", 45),
            ("51", 3),
            ("52", 12),
        ] {
            for index in 0..count {
                let age = (count - index) as u64;
                // Bursts of messages a few seconds apart, then a longer gap.
                let ms = now - age * 240_000 + (index as u64 % 3) * 20_000;
                let pool: Vec<&str> = match channel {
                    "50" => vec!["2", ME],
                    "51" => vec!["3"],
                    "52" => vec!["4", "5", "6", ME],
                    _ => vec!["2", "3", "4", "5", "6", "7", "8", ME],
                };
                let author = pool[(index / 3) % pool.len()];
                let content = LINES[(index * 7 + channel.len()) % LINES.len()];
                let mut message = world.message_at(channel, author, content, ms);
                world.decorate(&mut message, index, count);
                world
                    .messages
                    .entry(channel.into())
                    .or_default()
                    .push(message);
            }
        }
        let hour = 3_600_000;
        world.log_at(now - 26 * hour, "2", 22, Some("30"), Some("Scam links"));
        world.log_at(now - 25 * hour, "2", 72, Some("30"), None);
        world.log_at(now - 5 * hour, "2", 22, Some("31"), None);
        world.log_at(now - 3 * hour, "2", 10, Some("106"), None);
        world.log_at(now - 2 * hour, "2", 25, Some("3"), None);
        world.log_at(now - hour, "2", 40, None, None);
        world
    }

    fn log_at(
        &mut self,
        ms: u64,
        by: &str,
        action: u16,
        target: Option<&str>,
        reason: Option<&str>,
    ) {
        let id = self.snowflake(ms);
        self.audit.insert(
            0,
            json!({"id": id, "user_id": by, "target_id": target, "action_type": action, "reason": reason}),
        );
    }

    /// Writes down something the user just did in the first server.
    pub fn log(&mut self, action: u16, target: Option<&str>) {
        self.log_at(now_ms(), ME, action, target, None);
    }

    pub fn audit_log(&self) -> Value {
        let mut users: Vec<Value> = NAMES.iter().map(|(id, _)| user(id)).collect();
        users.push(self.me());
        users.extend(self.bans.iter().map(|ban| ban["user"].clone()));
        json!({"audit_log_entries": self.audit, "users": users, "webhooks": [], "integrations": []})
    }

    pub fn bans(&self) -> Value {
        Value::Array(self.bans.clone())
    }

    pub fn ban(&mut self, id: &str) {
        self.bans.push(json!({"user": user(id), "reason": null}));
    }

    pub fn unban(&mut self, id: &str) {
        self.bans.retain(|ban| ban["user"]["id"] != id);
    }

    /// Sets or removes what a role or member may do in a channel.
    pub fn set_overwrite(
        &mut self,
        channel: &str,
        target: &str,
        overwrite: Option<&Value>,
    ) -> Option<Value> {
        let mut overwrites = self.channel(channel)?["permission_overwrites"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        overwrites.retain(|existing| existing["id"] != target);
        if let Some(overwrite) = overwrite {
            let mut overwrite = overwrite.clone();
            overwrite["id"] = json!(target);
            overwrites.push(overwrite);
        }
        self.edit_channel(channel, &json!({"permission_overwrites": overwrites}))
    }

    fn guild_event(&self) -> Value {
        let icon = if self.has_icon {
            json!("rusticon")
        } else {
            Value::Null
        };
        json!({"id": "100", "name": self.guild_name, "icon": icon, "owner_id": "2"})
    }

    /// Changes the first server's name and icon as far as the patch says.
    pub fn edit_guild(&mut self, patch: &Value) -> Value {
        if let Some(name) = patch["name"].as_str() {
            self.guild_name = name.to_owned();
        }
        if let Some(icon) = patch.get("icon") {
            self.has_icon = !icon.is_null();
        }
        self.guild_event()
    }

    fn snowflake(&mut self, ms: u64) -> String {
        self.counter = (self.counter + 1) % 4096;
        (((ms - DISCORD_EPOCH_MS) << 22) | self.counter).to_string()
    }

    fn guild_of(channel: &str) -> Option<&'static str> {
        match channel.parse::<u64>().unwrap_or(0) {
            100..200 => Some("100"),
            200..300 => Some("200"),
            _ => None,
        }
    }

    fn message_at(&mut self, channel: &str, author: &str, content: &str, ms: u64) -> Value {
        let mut message = json!({
            "id": self.snowflake(ms), "channel_id": channel, "author": user(author), "content": content,
            "timestamp": timestamp(ms), "edited_timestamp": null, "type": 0, "mentions": [], "mention_roles": [],
            "mention_everyone": false, "attachments": [], "embeds": [], "pinned": false, "flags": 0, "tts": false
        });
        if let Some(guild) = Self::guild_of(channel) {
            message["guild_id"] = json!(guild);
            message["member"] = self.member(author);
            message["member"]
                .as_object_mut()
                .map(|m| m.remove("user_id"));
        }
        message
    }

    /// Sprinkles the richer message features over the generated history.
    fn decorate(&self, message: &mut Value, index: usize, count: usize) {
        let from_end = count - index;
        let base = &self.base;
        match from_end {
            4 => {
                message["content"] = json!("Here is the screenshot from last night");
                message["attachments"] = json!([{
                    "id": "9001", "filename": "screenshot.png", "size": 482_113, "content_type": "image/png",
                    "url": format!("{base}/cdn/attachments/9001/screenshot.png"),
                    "proxy_url": format!("{base}/cdn/attachments/9001/screenshot.png"), "width": 800, "height": 600
                }]);
                message["reactions"] = json!([
                    {"count": 3, "me": true, "emoji": {"id": null, "name": "🔥"}},
                    {"count": 1, "me": false, "emoji": {"id": null, "name": "👀"}}
                ]);
            }
            7 => {
                message["content"] = json!("the design doc is attached");
                message["attachments"] = json!([{
                    "id": "9002", "filename": "design-notes.pdf", "size": 1_240_000, "content_type": "application/pdf",
                    "url": format!("{base}/cdn/attachments/9002/design-notes.pdf")
                }]);
            }
            9 => {
                message["content"] = json!("https://github.com/rust-lang/rust");
                message["embeds"] = json!([{
                    "type": "article", "url": "https://github.com/rust-lang/rust", "color": 0x00de_a584,
                    "provider": {"name": "GitHub"}, "title": "rust-lang/rust",
                    "description": "Empowering everyone to build reliable and efficient software.",
                    "thumbnail": {"url": format!("{base}/cdn/embed/rust.png"),
                        "proxy_url": format!("{base}/cdn/embed/rust.png"), "width": 128, "height": 128}
                }]);
            }
            11 => {
                message["content"] =
                    json!(format!("<@{ME}> can you take a look at <#102>? cc <@&7>"));
                message["mentions"] = json!([user(ME)]);
                message["mention_roles"] = json!(["7"]);
            }
            13 => {
                message["edited_timestamp"] = message["timestamp"].clone();
            }
            2 => {
                message["content"] = json!("<:ferris:7001> <a:partyferris:7002> 🎉");
            }
            3 => {
                message["content"] = json!(concat!(
                    "# Release notes\n",
                    "## What changed\n",
                    "- Faster startup <:ferris:7001> and smoother scrolling\n",
                    "- Fixed the [login bug](https://example.com/bug)\n",
                    "  - also on Windows\n",
                    "1. Download the build\n",
                    "2. Install it\n",
                    "-# Built <t:1765476000:R>, meeting on <t:1765476000:D> at <t:1765476000:t>\n",
                    "@everyone please read before updating\n",
                    "```rust\nfn main() {\n    println!(\"hello\");\n}\n```"
                ));
                message["mention_everyone"] = json!(true);
            }
            5 => {
                message["content"] = json!("");
                message["poll"] = json!({
                    "question": {"text": "Which day works for the release?"},
                    "answers": [
                        {"answer_id": 1, "poll_media": {"text": "Friday", "emoji": {"id": null, "name": "🚀"}}},
                        {"answer_id": 2, "poll_media": {"text": "Saturday"}},
                        {"answer_id": 3, "poll_media": {"text": "Next week"}}
                    ],
                    "expiry": "2099-01-01T00:00:00+00:00", "allow_multiselect": false, "layout_type": 1,
                    "results": {"is_finalized": false, "answer_counts": [
                        {"id": 1, "count": 4, "me_voted": false}, {"id": 2, "count": 1, "me_voted": false}]}
                });
            }
            6 => {
                message["content"] = json!("");
                message["message_reference"] =
                    json!({"type": 1, "channel_id": "102", "message_id": "1"});
                message["message_snapshots"] = json!([{"message": {
                    "content": "The nightly build is green again, thanks everyone!",
                    "attachments": [], "embeds": [], "timestamp": message["timestamp"], "type": 0, "flags": 0
                }}]);
            }
            8 => {
                message["content"] = json!("clip from the demo");
                message["attachments"] = json!([{
                    "id": "9003", "filename": "demo.mp4", "size": 8_400_000, "content_type": "video/mp4",
                    "url": format!("{base}/cdn/attachments/9003/demo.mp4"),
                    "proxy_url": format!("{base}/cdn/attachments/9003/demo.mp4"), "width": 1280, "height": 720
                }, {
                    "id": "9004", "filename": "voice-note.ogg", "size": 96_000, "content_type": "audio/ogg",
                    "url": format!("{base}/cdn/attachments/9004/voice-note.ogg")
                }]);
            }
            _ => {}
        }
    }

    fn member(&self, id: &str) -> Value {
        let roles: Vec<&str> = match id {
            ME | "2" => vec!["7"],
            "3" | "4" => vec!["8"],
            _ => vec![],
        };
        let nick = if id == "3" {
            json!("Linus (kernel guy)")
        } else {
            Value::Null
        };
        let mut member = json!({"user_id": id, "roles": roles, "nick": nick, "joined_at": "2024-01-01T00:00:00+00:00"});
        if id == ME {
            member["nick"] = json!(self.nick);
        }
        if let Some(Value::Object(edit)) = self.member_edits.get(id) {
            for (key, value) in edit {
                member[key] = value.clone();
            }
        }
        member
    }

    /// A member as events about it carry it.
    fn member_event(&self, id: &str) -> Value {
        let mut member = self.member(id);
        member["guild_id"] = json!("100");
        member["user"] = if id == ME { self.me() } else { user(id) };
        member
    }

    /// Changes a member of the first server; returns the event to send.
    pub fn edit_member(&mut self, id: &str, patch: &Value) -> Value {
        let edit = self
            .member_edits
            .entry(id.to_owned())
            .or_insert_with(|| json!({}));
        for (key, value) in patch.as_object().into_iter().flatten() {
            edit[key] = value.clone();
        }
        self.member_event(id)
    }

    /// A moderator's change to someone in voice; the state to announce.
    pub fn edit_voice(&mut self, id: &str, patch: &Value) -> Option<Value> {
        let index = self.voice.iter().position(|state| state["user_id"] == id)?;
        let mut changed = false;
        for (key, field) in [
            ("mute", "mute"),
            ("deaf", "deaf"),
            ("channel_id", "channel_id"),
        ] {
            if let Some(value) = patch.get(key) {
                self.voice[index][field] = value.clone();
                changed = true;
            }
        }
        if !changed {
            return None;
        }
        let mut state = self.voice[index].clone();
        state["guild_id"] = json!("100");
        state["member"] = self.member(id);
        if state["channel_id"].is_null() {
            self.voice.remove(index);
        }
        Some(state)
    }

    pub fn set_role(&mut self, id: &str, role: &str, has: bool) -> Value {
        let mut roles: Vec<Value> = self.member(id)["roles"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        roles.retain(|held| held != role);
        if has {
            roles.push(json!(role));
        }
        self.edit_member(id, &json!({"roles": roles}))
    }

    /// Takes a member out of the first server.
    pub fn remove_member(&mut self, id: &str) {
        self.removed.insert(id.to_owned());
    }

    pub fn create_role(&mut self, body: &Value) -> Value {
        let mut role = json!({"id": (300 + self.roles.len()).to_string(), "name": "new role", "permissions": "0",
            "position": 1, "color": 0, "hoist": false, "mentionable": false});
        for (key, value) in body.as_object().into_iter().flatten() {
            role[key] = value.clone();
        }
        self.roles.push(role.clone());
        role
    }

    pub fn edit_role(&mut self, id: &str, patch: &Value) -> Option<Value> {
        let role = self.roles.iter_mut().find(|role| role["id"] == id)?;
        for (key, value) in patch.as_object().into_iter().flatten() {
            role[key] = value.clone();
        }
        Some(role.clone())
    }

    pub fn delete_role(&mut self, id: &str) {
        self.roles.retain(|role| role["id"] != id);
    }

    /// One channel of the first server as events carry it.
    pub fn channel(&self, id: &str) -> Option<Value> {
        let mut channel = self
            .channels_100()
            .as_array()?
            .iter()
            .find(|channel| channel["id"] == id)?
            .clone();
        channel["guild_id"] = json!("100");
        Some(channel)
    }

    pub fn edit_channel(&mut self, id: &str, patch: &Value) -> Option<Value> {
        self.channel(id)?;
        let edit = self
            .channel_edits
            .entry(id.to_owned())
            .or_insert_with(|| json!({}));
        for (key, value) in patch.as_object().into_iter().flatten() {
            edit[key] = value.clone();
        }
        self.channel(id)
    }

    pub fn create_channel(&mut self, body: &Value) -> Value {
        let id = (140 + self.added_channels.len()).to_string();
        let mut channel = body.clone();
        channel["id"] = json!(id);
        channel["position"] = json!(10 + self.added_channels.len());
        self.added_channels.push(channel);
        self.channel(&id).unwrap_or_default()
    }

    pub fn delete_channel(&mut self, id: &str) -> Option<Value> {
        let channel = self.channel(id)?;
        self.channel_edits.insert(id.to_owned(), Value::Null);
        Some(channel)
    }

    fn channels_100(&self) -> Value {
        let last = |channel: &str| {
            self.messages
                .get(channel)
                .and_then(|m| m.last())
                .map_or(Value::Null, |m| m["id"].clone())
        };
        let mut channels = json!([
            {"id": "110", "type": 4, "name": "Text channels", "position": 0},
            {"id": "101", "type": 0, "name": "general", "position": 0, "parent_id": "110",
                "topic": "Anything Rust. Be kind.", "last_message_id": last("101")},
            {"id": "102", "type": 0, "name": "help", "position": 1, "parent_id": "110", "last_message_id": last("102")},
            {"id": "105", "type": 5, "name": "announcements", "position": 2, "parent_id": "110",
                "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": "2048"}]},
            {"id": "106", "type": 0, "name": "mods-only", "position": 3, "parent_id": "110", "last_message_id": last("106"),
                "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": "1024"},
                    {"id": "7", "type": 0, "allow": "1024", "deny": "0"}]},
            {"id": "107", "type": 0, "name": "secret-admin", "topic": "Release planning for the admins.", "position": 4, "parent_id": "110",
                "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": "1024"}]},
            {"id": "120", "type": 4, "name": "Voice channels", "position": 1},
            {"id": "121", "type": 2, "name": "Lounge", "position": 0, "parent_id": "120", "bitrate": 64000, "user_limit": 0},
            {"id": "122", "type": 2, "name": "Pair programming", "position": 1, "parent_id": "120", "user_limit": 2}
        ]);
        let list = channels.as_array_mut().expect("an array");
        list.extend(self.added_channels.iter().cloned());
        list.retain(|channel| {
            let id = channel["id"].as_str().unwrap_or_default();
            self.channel_edits.get(id) != Some(&Value::Null)
        });
        for channel in list {
            let id = channel["id"].as_str().unwrap_or_default().to_owned();
            if let Some(Value::Object(edit)) = self.channel_edits.get(&id) {
                for (key, value) in edit {
                    channel[key] = value.clone();
                }
            }
        }
        channels
    }

    pub fn ready(&self) -> Value {
        let last = |channel: &str| {
            self.messages
                .get(channel)
                .and_then(|m| m.last())
                .map_or(Value::Null, |m| m["id"].clone())
        };
        let mut users: Vec<Value> = NAMES.iter().map(|(id, _)| user(id)).collect();
        users.push(user(ME));
        let mut dms = self.dms.clone();
        for dm in &mut dms {
            dm["last_message_id"] = last(dm["id"].as_str().unwrap_or(""));
        }
        // Everything is read except #help, one DM and the second server.
        let mut read: Vec<Value> = ["101", "106", "52"]
            .iter()
            .map(|c| json!({"id": c, "last_message_id": last(c), "mention_count": 0, "flags": 0}))
            .collect();
        // The first DM was answered from another device: the read marker
        // stayed behind the newest message, and nothing is counted. The
        // second one has three messages waiting.
        let first = self
            .messages
            .get("50")
            .and_then(|m| m.first())
            .map_or(Value::Null, |m| m["id"].clone());
        read.push(json!({"id": "50", "last_message_id": first, "mention_count": 0, "flags": 0}));
        read.push(json!({"id": "51", "last_message_id": "0", "mention_count": 3, "flags": 0}));
        let small = |id: &str, name: &str| {
            json!({
                "id": id, "member_count": 5, "large": false, "data_mode": "full",
                "joined_at": "2025-06-01T00:00:00+00:00",
                "properties": {"id": id, "name": name, "icon": null, "owner_id": "9"},
                "roles": [{"id": id, "name": "@everyone", "permissions": "1071698660929", "position": 0}],
                "emojis": [],
                "channels": [{"id": format!("{id}1"), "type": 0, "name": "general", "position": 0}],
                "threads": []
            })
        };
        json!({
            "v": 9,
            "session_id": "mock-session",
            "resume_gateway_url": Value::Null,
            "user": user(ME),
            "users": users,
            "sessions": [{"session_id": "mock-session", "status": "online", "activities": []}],
            "guilds": [
                {
                    "id": "100", "member_count": 12, "large": false, "data_mode": "full", "joined_at": "2024-01-01T00:00:00+00:00",
                    "properties": self.guild_event(),
                    "roles": self.roles,
                    "emojis": [{"id": "7001", "name": "ferris", "animated": false}, {"id": "7002", "name": "partyferris", "animated": true}],
                    "stickers": [
                        {"id": "7101", "name": "Ferris wave", "tags": "wave,hello", "type": 2, "format_type": 1, "guild_id": "100", "available": true},
                        {"id": "7102", "name": "Borrow checker", "tags": "angry,compile", "type": 2, "format_type": 1, "guild_id": "100", "available": true},
                        {"id": "7103", "name": "It compiles", "tags": "party,yes", "type": 2, "format_type": 4, "guild_id": "100", "available": true},
                        {"id": "7104", "name": "Lottie crab", "tags": "crab", "type": 2, "format_type": 3, "guild_id": "100", "available": true}
                    ],
                    "channels": self.channels_100(),
                    "threads": [{"id": "130", "type": 11, "name": "Async traits megathread", "parent_id": "101",
                        "thread_metadata": {"archived": false, "locked": false}, "last_message_id": null}],
                    "stage_instances": [], "guild_scheduled_events": []
                },
                {
                    "id": "200", "member_count": 48213, "large": true, "data_mode": "full", "joined_at": "2025-01-01T00:00:00+00:00",
                    "properties": {"id": "200", "name": "Gaming Hub", "icon": null, "owner_id": "9"},
                    "roles": [{"id": "200", "name": "@everyone", "permissions": "1071698660929", "position": 0}],
                    "emojis": [],
                    "channels": [
                        {"id": "201", "type": 0, "name": "lobby", "position": 0, "last_message_id": last("201")},
                        {"id": "202", "type": 0, "name": "looking-for-group", "position": 1},
                        {"id": "203", "type": 0, "name": "memes", "position": 2, "last_message_id": "9999999999999999999"},
                        {"id": "204", "type": 15, "name": "guides", "position": 3},
                        {"id": "221", "type": 2, "name": "Squad 1", "position": 0}
                    ],
                    "threads": []
                },
                // Sent in no particular order, as Discord does.
                small("500", "Zed Editors"),
                small("300", "Minecraft TR"),
                small("600", "New Arrivals"),
                small("400", "Valorant Squad")
            ],
            "merged_members": [
                [self.member(ME)],
                [json!({"user_id": ME, "roles": []})],
                [json!({"user_id": ME, "roles": []})],
                [json!({"user_id": ME, "roles": []})],
                [json!({"user_id": ME, "roles": []})],
                [json!({"user_id": ME, "roles": []})]
            ],
            "private_channels": dms,
            "relationships": [
                {"id": "2", "type": 1, "user_id": "2", "nickname": null},
                {"id": "3", "type": 1, "user_id": "3", "nickname": null},
                {"id": "4", "type": 1, "user_id": "4", "nickname": null},
                {"id": "10", "type": 3, "user_id": "10", "nickname": null},
                {"id": "11", "type": 4, "user_id": "11", "nickname": null},
                {"id": "9", "type": 2, "user_id": "9", "nickname": null}
            ],
            "read_state": {"entries": read, "partial": false, "version": 1},
            "user_guild_settings": {"entries": self.settings.values().cloned().collect::<Vec<_>>(), "partial": false, "version": 1},
            "user_settings_proto": self.merged_settings(),
            "notes": {},
            "country_code": "TR"
        })
    }

    pub fn ready_supplemental(&self) -> Value {
        json!({
            "guilds": [
                {"id": "100", "voice_states": self.voice},
                {"id": "200", "voice_states": []}
            ],
            "merged_members": [[self.member("5"), self.member("6")], []],
            "merged_presences": {
                "friends": [
                    {"user_id": "2", "status": "online", "activities": [{"name": "Visual Studio Code", "type": 0}]},
                    {"user_id": "3", "status": "idle", "activities": [spotify()]},
                    {"user_id": "4", "status": "dnd", "activities": [{"name": "Custom Status", "type": 4, "state": "in a meeting"}]}
                ],
                "guilds": [[], []]
            },
            "lazy_private_channels": [],
            "disclose": []
        })
    }

    pub fn member_list(&self, guild: &str) -> Value {
        let entry = |id: &str, status: &str| {
            let mut member = self.member(id);
            member["user"] = user(id);
            member["presence"] = json!({"user": {"id": id}, "status": status, "activities": if id == "2" {
                json!([{"name": "Visual Studio Code", "type": 0}])
            } else if id == "3" {
                json!([spotify()])
            } else {
                json!([])
            }});
            json!({"member": member})
        };
        let items = if guild == "100" {
            // Grouped as Discord does: by the highest listed role while
            // online, then everyone else online, then offline.
            let people = [
                (ME, "online"),
                ("2", "online"),
                ("3", "idle"),
                ("4", "dnd"),
                ("5", "online"),
                ("6", "online"),
                ("12", "online"),
                ("7", "offline"),
                ("8", "offline"),
                ("9", "offline"),
                ("10", "offline"),
                ("11", "offline"),
            ];
            let mut items = Vec::new();
            for group in ["7", "8", "online", "offline"] {
                let members: Vec<(&str, &str)> = people
                    .into_iter()
                    .filter(|(id, _)| !self.removed.contains(*id))
                    .filter(|(id, status)| {
                        let member = self.member(id);
                        let has = |role: &str| {
                            member["roles"]
                                .as_array()
                                .is_some_and(|r| r.contains(&json!(role)))
                        };
                        let listed = if *status == "offline" {
                            "offline"
                        } else if has("7") {
                            "7"
                        } else if has("8") {
                            "8"
                        } else {
                            "online"
                        };
                        listed == group
                    })
                    .collect();
                if members.is_empty() {
                    continue;
                }
                items.push(json!({"group": {"id": group, "count": members.len()}}));
                items.extend(members.into_iter().map(|(id, status)| entry(id, status)));
            }
            Value::Array(items)
        } else {
            json!([{"group": {"id": "online", "count": 2}}, entry(ME, "online"), entry("9", "online")])
        };
        json!({
            "guild_id": guild, "id": "everyone", "member_count": if guild == "100" { 12 } else { 48213 },
            "online_count": if guild == "100" { 7 } else { 2 },
            "groups": [], "ops": [{"op": "SYNC", "range": [0, 99], "items": items}]
        })
    }

    pub fn page(
        &self,
        channel: &str,
        limit: usize,
        before: Option<u64>,
        around: Option<u64>,
    ) -> Value {
        let Some(all) = self.messages.get(channel) else {
            return json!([]);
        };
        let id = |m: &Value| {
            m["id"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let end = match (before, around) {
            (Some(before), _) => all.partition_point(|m| id(m) < before),
            (_, Some(around)) => {
                (all.partition_point(|m| id(m) <= around) + limit / 2).min(all.len())
            }
            _ => all.len(),
        };
        let start = end.saturating_sub(limit);
        // The API returns newest first.
        Value::Array(all[start..end].iter().rev().cloned().collect())
    }

    pub fn create_message(
        &mut self,
        channel: &str,
        author: &str,
        content: &str,
        body: &Value,
        files: &[(String, usize)],
    ) -> Value {
        let mut message = self.message_at(channel, author, content, now_ms());
        if !body["nonce"].is_null() {
            message["nonce"] = body["nonce"].clone();
        }
        for key in [
            "mentions",
            "mention_everyone",
            "mention_roles",
            "embeds",
            "attachments",
        ] {
            if !body[key].is_null() {
                message[key] = body[key].clone();
            }
        }
        if content.contains(&format!("<@{ME}>")) {
            message["mentions"] = json!([user(ME)]);
        }
        if let Some(stickers) = body["sticker_ids"].as_array() {
            message["sticker_items"] = stickers
                .iter()
                .map(|id| json!({"id": id, "name": "Sticker", "format_type": 1}))
                .collect();
        }
        if body["message_reference"]["type"] == 1 {
            let reference = &body["message_reference"];
            let original = reference["channel_id"]
                .as_str()
                .and_then(|from| self.messages.get(from))
                .and_then(|all| all.iter().find(|m| m["id"] == reference["message_id"]))
                .cloned()
                .unwrap_or(Value::Null);
            message["message_reference"] = reference.clone();
            message["message_snapshots"] = json!([{"message": {
                "content": original["content"], "attachments": original["attachments"],
                "embeds": original["embeds"], "timestamp": original["timestamp"], "type": 0, "flags": 0
            }}]);
        } else if let Some(reference) = body["message_reference"]["message_id"].as_str() {
            message["type"] = json!(19);
            message["message_reference"] = json!({"message_id": reference, "channel_id": channel});
            message["referenced_message"] = self
                .messages
                .get(channel)
                .and_then(|all| all.iter().find(|m| m["id"] == reference))
                .cloned()
                .unwrap_or(Value::Null);
        }
        if !files.is_empty() {
            let base = &self.base;
            let attachments: Vec<Value> = files
                .iter()
                .map(|(name, size)| {
                    let id = self.counter + 9100;
                    let image = name.ends_with(".png") || name.ends_with(".jpg") || name.ends_with(".jpeg");
                    let mut attachment = json!({"id": id.to_string(), "filename": name, "size": size,
                        "url": format!("{base}/cdn/attachments/{id}/{name}"),
                        "proxy_url": format!("{base}/cdn/attachments/{id}/{name}")});
                    if image {
                        attachment["content_type"] = json!("image/png");
                        attachment["width"] = json!(640);
                        attachment["height"] = json!(480);
                    }
                    attachment
                })
                .collect();
            message["attachments"] = Value::Array(attachments);
        }
        self.messages
            .entry(channel.to_owned())
            .or_default()
            .push(message.clone());
        message
    }

    /// Sets the user's votes in a poll; returns the answers whose vote
    /// changed and whether it was added.
    pub fn vote(&mut self, channel: &str, message: &str, answers: &[u64]) -> Vec<(u64, bool)> {
        let mut changes = Vec::new();
        let Some(found) = self.find(channel, message) else {
            return changes;
        };
        let ids: Vec<u64> = found["poll"]["answers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|answer| answer["answer_id"].as_u64())
            .collect();
        let counts = &mut found["poll"]["results"]["answer_counts"];
        for id in ids {
            let list = counts.as_array_mut().expect("poll counts");
            let index = match list.iter().position(|count| count["id"] == id) {
                Some(index) => index,
                None => {
                    list.push(json!({"id": id, "count": 0, "me_voted": false}));
                    list.len() - 1
                }
            };
            let voted = list[index]["me_voted"] == true;
            let wanted = answers.contains(&id);
            if voted != wanted {
                let count = list[index]["count"].as_u64().unwrap_or(0);
                list[index]["count"] = json!(if wanted {
                    count + 1
                } else {
                    count.saturating_sub(1)
                });
                list[index]["me_voted"] = json!(wanted);
                changes.push((id, wanted));
            }
        }
        changes
    }

    fn find(&mut self, channel: &str, message: &str) -> Option<&mut Value> {
        self.messages
            .get_mut(channel)?
            .iter_mut()
            .find(|m| m["id"] == message)
    }

    pub fn edit_message(&mut self, channel: &str, message: &str, content: &str) -> Option<Value> {
        let edited = timestamp(now_ms());
        let found = self.find(channel, message)?;
        found["content"] = json!(content);
        found["edited_timestamp"] = json!(edited);
        Some(found.clone())
    }

    pub fn delete_message(&mut self, channel: &str, message: &str) -> bool {
        let Some(all) = self.messages.get_mut(channel) else {
            return false;
        };
        let before = all.len();
        all.retain(|m| m["id"] != message);
        all.len() != before
    }

    pub fn set_pinned(&mut self, channel: &str, message: &str, pinned: bool) {
        if let Some(found) = self.find(channel, message) {
            found["pinned"] = json!(pinned);
        }
    }

    pub fn pins(&self, channel: &str) -> Value {
        let pinned = self
            .messages
            .get(channel)
            .into_iter()
            .flatten()
            .filter(|m| m["pinned"] == true);
        Value::Array(pinned.rev().cloned().collect())
    }

    fn gif(&self, slug: &str, index: u32) -> Value {
        let base = &self.base;
        let height = 280 + (index * 97) % 300;
        json!({
            "id": format!("{slug}-{index}"), "title": format!("{slug} {index}"),
            "url": format!("https://klipy.com/gifs/{slug}-{index}"),
            "src": format!("{base}/cdn/gifs/{slug}-{index}.webm"),
            "gif_src": format!("{base}/cdn/gifs/{slug}-{index}.webp?size=256"),
            "width": 480, "height": height,
            "preview": format!("{base}/cdn/gifs/{slug}-{index}.webm")
        })
    }

    /// What the GIF picker shows before a search.
    pub fn gifs_trending(&self) -> Value {
        let base = &self.base;
        let names = [
            "hello",
            "lol",
            "love",
            "happy birthday",
            "thank you",
            "excited",
            "yes",
            "no",
            "sorry",
            "happy",
            "sad",
            "good morning",
        ];
        let categories: Vec<Value> = names
            .iter()
            .map(|name| {
                let file = name.replace(' ', "-");
                json!({"name": name, "src": format!("{base}/cdn/gifs/tile-{file}.webp?size=256")})
            })
            .collect();
        json!({"categories": categories, "gifs": [self.gif("trending", 0)]})
    }

    /// GIFs for a search; "nothing" finds none.
    pub fn gifs_search(&self, query: &str) -> Value {
        if query == "nothing" {
            return json!([]);
        }
        let slug = query.replace(' ', "-");
        Value::Array((0..14).map(|index| self.gif(&slug, index)).collect())
    }

    pub fn sticker_packs(&self) -> Value {
        json!({"sticker_packs": [{
            "id": "7200", "name": "Wumpus Beyond", "description": "", "sku_id": "7200",
            "stickers": [
                {"id": "7201", "name": "Wave", "tags": "hello,hi", "type": 1, "format_type": 3, "pack_id": "7200"},
                {"id": "7202", "name": "Thumbs up", "tags": "yes,ok", "type": 1, "format_type": 2, "pack_id": "7200"},
                {"id": "7203", "name": "Sad", "tags": "cry", "type": 1, "format_type": 2, "pack_id": "7200"}
            ]
        }]})
    }

    /// The messages that mention the signed-in user, newest first.
    pub fn mentions(&self) -> Value {
        let mut found: Vec<Value> = self
            .messages
            .values()
            .flatten()
            .filter(|m| {
                m["mention_everyone"] == true
                    || m["mentions"]
                        .as_array()
                        .is_some_and(|users| users.iter().any(|u| u["id"] == ME))
            })
            .cloned()
            .collect();
        found.sort_by_key(|m| {
            std::cmp::Reverse(m["id"].as_str().unwrap_or("").parse::<u64>().unwrap_or(0))
        });
        found.truncate(25);
        Value::Array(found)
    }

    pub fn react(&mut self, channel: &str, message: &str, emoji: &Value, add: bool) {
        let Some(found) = self.find(channel, message) else {
            return;
        };
        if !found["reactions"].is_array() {
            found["reactions"] = json!([]);
        }
        let Some(list) = found["reactions"].as_array_mut() else {
            return;
        };
        let position = list
            .iter()
            .position(|r| r["emoji"]["name"] == emoji["name"]);
        match (position, add) {
            (Some(index), true) => {
                list[index]["count"] = json!(list[index]["count"].as_u64().unwrap_or(0) + 1);
                list[index]["me"] = json!(true);
            }
            (None, true) => list.push(json!({"count": 1, "me": true, "emoji": emoji})),
            (Some(index), false) => {
                let count = list[index]["count"].as_u64().unwrap_or(1).saturating_sub(1);
                if count == 0 {
                    list.remove(index);
                } else {
                    list[index]["count"] = json!(count);
                    list[index]["me"] = json!(false);
                }
            }
            (None, false) => {}
        }
    }

    /// Finds messages by words and by the filters Discord's search takes:
    /// `author_id`, `mentions` and `has`.
    pub fn search(
        &self,
        guild: Option<&str>,
        channel: Option<&str>,
        params: &std::collections::HashMap<String, String>,
    ) -> Value {
        let needle = params
            .get("content")
            .map(|content| content.to_lowercase())
            .unwrap_or_default();
        let author = params.get("author_id");
        let mentions = params.get("mentions");
        let has = params.get("has").map(String::as_str);
        let filtered = author.is_some() || mentions.is_some() || has.is_some();
        let mut hits: Vec<Value> = Vec::new();
        for (id, messages) in &self.messages {
            let in_scope = match (guild, channel) {
                (_, Some(channel)) => id == channel,
                (Some(guild), None) => Self::guild_of(id) == Some(guild),
                (None, None) => false,
            };
            if !in_scope {
                continue;
            }
            for message in messages {
                let content = message["content"].as_str().unwrap_or("");
                let filled = |key: &str| message[key].as_array().is_some_and(|a| !a.is_empty());
                let matches = content.to_lowercase().contains(&needle)
                    && author.is_none_or(|id| message["author"]["id"] == id.as_str())
                    && mentions.is_none_or(|id| {
                        message["mentions"]
                            .as_array()
                            .is_some_and(|users| users.iter().any(|u| u["id"] == id.as_str()))
                    })
                    && match has {
                        Some("link") => content.contains("http"),
                        Some("embed") => filled("embeds"),
                        Some("file" | "image") => filled("attachments"),
                        Some(_) => false,
                        None => true,
                    };
                if matches && (!needle.is_empty() || filtered) {
                    let mut hit = message.clone();
                    hit["hit"] = json!(true);
                    hits.push(json!([hit]));
                }
            }
        }
        hits.sort_by_key(|hit| {
            std::cmp::Reverse(
                hit[0]["id"]
                    .as_str()
                    .unwrap_or("")
                    .parse::<u64>()
                    .unwrap_or(0),
            )
        });
        let total = hits.len();
        hits.truncate(25);
        json!({"total_results": total, "messages": hits, "analytics_id": "mock"})
    }

    /// The server bar order and the status as one set of account settings:
    /// two encoded messages one after the other read as both together.
    pub fn merged_settings(&self) -> String {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        let mut bytes = STANDARD.decode(&self.settings_proto).unwrap_or_default();
        bytes.extend(STANDARD.decode(&self.status_proto).unwrap_or_default());
        STANDARD.encode(bytes)
    }

    /// A private channel the way the gateway sends it: with whole users.
    fn dm_full(dm: &Value) -> Value {
        let mut channel = dm.clone();
        let users: Vec<Value> = dm["recipient_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(user)
            .collect();
        channel["recipients"] = json!(users);
        channel
    }

    pub fn create_group(&mut self, users: &[String]) -> Value {
        let dm = json!({"id": (60 + self.dms.len()).to_string(), "type": 3, "name": null,
            "owner_id": ME, "recipient_ids": users, "last_message_id": null});
        self.dms.push(dm.clone());
        Self::dm_full(&dm)
    }

    /// Closes a conversation or leaves a group.
    pub fn close_dm(&mut self, id: &str) -> Option<Value> {
        let index = self.dms.iter().position(|dm| dm["id"] == id)?;
        Some(Self::dm_full(&self.dms.remove(index)))
    }

    pub fn add_recipient(&mut self, id: &str, user_id: &str) -> Option<Value> {
        let dm = self
            .dms
            .iter_mut()
            .find(|dm| dm["id"] == id && dm["type"] == 3)?;
        let ids = dm["recipient_ids"].as_array_mut()?;
        if !ids.iter().any(|there| there == user_id) {
            ids.push(json!(user_id));
        }
        Some(Self::dm_full(dm))
    }

    pub fn rename_group(&mut self, id: &str, name: &Value) -> Option<Value> {
        let dm = self
            .dms
            .iter_mut()
            .find(|dm| dm["id"] == id && dm["type"] == 3)?;
        dm["name"] = name.clone();
        Some(Self::dm_full(dm))
    }

    pub fn dm_with(&mut self, user_id: &str) -> (Value, bool) {
        let existing = self
            .dms
            .iter()
            .find(|dm| dm["type"] == 1 && dm["recipient_ids"][0] == user_id);
        let (mut channel, created) = match existing {
            Some(dm) => (dm.clone(), false),
            None => {
                let dm = json!({"id": (60 + self.dms.len()).to_string(), "type": 1, "recipient_ids": [user_id],
                    "last_message_id": null});
                self.dms.push(dm.clone());
                (dm, true)
            }
        };
        channel["recipients"] = json!([user(user_id)]);
        (channel, created)
    }

    pub fn update_settings(&mut self, guild: &str, patch: &Value) -> Value {
        let key = guild.to_owned();
        let guild_id = if guild == "@me" {
            Value::Null
        } else {
            json!(guild)
        };
        let settings = self.settings.entry(key).or_insert_with(|| {
            json!({"guild_id": guild_id, "muted": false, "message_notifications": 0, "suppress_everyone": false,
                "suppress_roles": false, "channel_overrides": [], "version": 1})
        });
        if let Some(muted) = patch["muted"].as_bool() {
            settings["muted"] = json!(muted);
            settings["mute_config"] = patch["mute_config"].clone();
        }
        if let Some(level) = patch["message_notifications"].as_u64() {
            settings["message_notifications"] = json!(level);
        }
        for flag in ["suppress_everyone", "suppress_roles"] {
            if let Some(on) = patch[flag].as_bool() {
                settings[flag] = json!(on);
            }
        }
        if let (Some(overrides), Some(list)) = (
            patch["channel_overrides"].as_object(),
            settings["channel_overrides"].as_array_mut(),
        ) {
            for (channel, change) in overrides {
                // Only what the change names is replaced.
                let mut entry = list
                    .iter()
                    .find(|o| o["channel_id"] == channel.as_str())
                    .cloned()
                    .unwrap_or_else(|| json!({"muted": false, "message_notifications": 3}));
                if let Some(fields) = change.as_object() {
                    for (name, value) in fields {
                        entry[name] = value.clone();
                    }
                }
                entry["channel_id"] = json!(channel);
                list.retain(|o| o["channel_id"] != channel.as_str());
                list.push(entry);
            }
        }
        settings.clone()
    }

    /// Sets the user's own nickname; returns the member as events carry it.
    pub fn set_nick(&mut self, guild: &str, nick: Option<String>) -> Value {
        self.nick = nick.filter(|nick| !nick.is_empty());
        let mut member = self.member_event(ME);
        member["guild_id"] = json!(guild);
        member
    }

    /// The user's own account as events carry it.
    pub fn me(&self) -> Value {
        let mut me = user(ME);
        me["global_name"] = json!(self.display_name);
        me
    }

    pub fn set_display_name(&mut self, name: Option<String>) -> Value {
        self.display_name = name.filter(|name| !name.is_empty());
        self.me()
    }

    pub fn profile(&self) -> Value {
        json!({"user": self.me(),
            "user_profile": {"bio": self.profile.0, "pronouns": self.profile.1}})
    }

    /// Anybody's profile: the signed-in user's own, or one made up from
    /// the id, with emblems and shared servers.
    pub fn profile_of(&self, id: &str) -> Value {
        if id == ME {
            return self.profile();
        }
        let number: u64 = id.parse().unwrap_or(0);
        let mut badges =
            vec![json!({"id": "account_age", "description": "Account Age", "icon": "age1"})];
        if number.is_multiple_of(2) {
            badges.push(
                json!({"id": "premium", "description": "Nitro", "icon": "nitro1",
                "link": "https://discord.com/settings/premium"}),
            );
        }
        if number.is_multiple_of(3) {
            badges
                .push(json!({"id": "quest_completed", "description": "Quests", "icon": "quest1"}));
        }
        json!({
            "user": user(id),
            "user_profile": {"bio": format!("Mostly here for the compiler errors. #{number}"), "pronouns": "",
                "accent_color": 0x0035_6bc4 + number * 0x0010_2030 % 0x00ff_ffff, "banner": null},
            "badges": badges,
            "mutual_guilds": [{"id": "100", "nick": null}, {"id": "200", "nick": null}],
            "widgets": [{"id": "9900", "updated_at": "2026-11-22T16:47:18+00:00", "data": {"type": "played_games",
                "games": (0..5 + number % 3).map(|n| json!({"game_id": (9901 + n).to_string(), "comment": null, "tags": []})).collect::<Vec<_>>()}}],
            "mutual_friends": [], "connected_accounts": [], "premium_type": 0
        })
    }

    /// Details of games; the third has no cover, only an icon.
    pub fn games(&self, ids: &[String]) -> Value {
        let base = &self.base;
        Value::Array(
            ids.iter()
                .map(|id| {
                    let cover = if id == "9903" {
                        Value::Null
                    } else {
                        json!({"type": "url", "value": format!("{base}/cdn/games/{id}.jpg?size=256")})
                    };
                    json!({"id": id, "name": format!("Game {id}"), "icon_hash": format!("icon{id}"),
                        "media": {"cover": cover}})
                })
                .collect(),
        )
    }

    pub fn set_profile(&mut self, patch: &Value) -> Value {
        if let Some(bio) = patch["bio"].as_str() {
            self.profile.0 = bio.to_owned();
        }
        if let Some(pronouns) = patch["pronouns"].as_str() {
            self.profile.1 = pronouns.to_owned();
        }
        self.profile()
    }
}
