//! Made-up data for `rustcord --demo`: the interface without a network.

use rustcord_proto::Id;
use rustcord_proto::gateway::Event;
use rustcord_proto::model::Message;
use serde_json::{Value, json};

pub const GUILD: Id = Id(100);
pub const CHANNEL: Id = Id(101);

/// Number of made-up messages; fills the per-channel buffer.
const MESSAGE_COUNT: u64 = 200;

/// A snowflake whose timestamp is `minutes_ago` before now.
fn snowflake(minutes_ago: u64, sequence: u64) -> u64 {
    let now_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0);
    let ms = now_ms
        .saturating_sub(minutes_ago * 60_000)
        .saturating_sub(1_420_070_400_000);
    (ms << 22) | sequence
}

pub fn ready() -> Event {
    let latest = snowflake(0, MESSAGE_COUNT).to_string();
    Event::from_dispatch(
        "READY",
        json!({
            "session_id": "demo",
            "user": {"id": "1", "username": "you", "global_name": "You"},
            "guilds": [
                {"id": "100", "name": "Rust Lovers", "channels": [
                    {"id": "101", "type": 0, "name": "general", "position": 0,
                     "topic": "Anything goes. Be kind.", "last_message_id": latest},
                    {"id": "102", "type": 0, "name": "announcements", "position": 1, "last_message_id": "5"},
                    {"id": "110", "type": 4, "name": "Projects", "position": 2},
                    {"id": "111", "type": 0, "name": "show-and-tell", "position": 0, "parent_id": "110",
                     "last_message_id": "9"},
                    {"id": "112", "type": 0, "name": "help", "position": 1, "parent_id": "110"},
                    {"id": "120", "type": 4, "name": "Voice", "position": 3},
                    {"id": "121", "type": 2, "name": "Lounge", "position": 0, "parent_id": "120"}
                ]},
                {"id": "200", "name": "Game Night", "channels": [
                    {"id": "201", "type": 0, "name": "lobby", "position": 0, "last_message_id": "7"}
                ]},
                {"id": "300", "name": "Mechanical Keyboards", "channels": [
                    {"id": "301", "type": 0, "name": "builds", "position": 0}
                ]}
            ],
            "private_channels": [
                {"id": "50", "type": 1, "last_message_id": "8",
                 "recipients": [{"id": "2", "username": "ferris", "global_name": "Ferris"}]},
                {"id": "51", "type": 3, "last_message_id": "6", "recipients": [
                    {"id": "3", "username": "ada"}, {"id": "4", "username": "grace"}]}
            ],
            "read_state": [
                {"id": "101", "last_message_id": latest, "mention_count": 0},
                {"id": "102", "last_message_id": "5", "mention_count": 0},
                {"id": "111", "last_message_id": "1", "mention_count": 2},
                {"id": "201", "last_message_id": "1", "mention_count": 0},
                {"id": "50", "last_message_id": "8", "mention_count": 0},
                {"id": "51", "last_message_id": "6", "mention_count": 0}
            ]
        }),
    )
}

pub fn messages() -> Vec<Message> {
    const AUTHORS: [(&str, &str); 4] =
        [("2", "Ferris"), ("3", "Ada"), ("4", "Grace"), ("1", "You")];
    const LINES: [&str; 10] = [
        "Has anyone tried the new release yet?",
        "Yes! Compile times are **noticeably** better.",
        "I hit a borrow checker error in `fn render` again, classic.",
        "> measure first\nAlways good advice.",
        "Docs are here: https://doc.rust-lang.org/book/ and they are _really_ good.",
        "```rust\nfn main() {\n    println!(\"hello\");\n}\n```",
        "<@1> can you take a look at <#111> when you have a minute?",
        "That was ~~terrible~~ a learning experience.",
        "Short one.",
        "A longer message to see how wrapping behaves when the text runs past the edge of the \
         column, because chat is mostly made of people who do not press enter very often.",
    ];

    (0..MESSAGE_COUNT)
        .map(|index| {
            // Bursts of three messages per author, a few minutes apart.
            let (author_id, author) = AUTHORS[(index / 3) as usize % AUTHORS.len()];
            let minutes_ago = (MESSAGE_COUNT - index) * 3;
            let mut message: Value = json!({
                "id": snowflake(minutes_ago, index).to_string(),
                "channel_id": CHANNEL.to_string(),
                "author": {"id": author_id, "username": author.to_lowercase(), "global_name": author},
                "content": LINES[index as usize % LINES.len()],
                "mentions": [{"id": "1", "username": "you", "global_name": "You"}]
            });
            if index % 17 == 0 {
                message["attachments"] = json!([{"id": "1", "filename": "screenshot.png", "size": 1}]);
            }
            if index % 23 == 0 {
                message["edited_timestamp"] = json!("2026-01-01T00:00:00+00:00");
            }
            serde_json::from_value(message).expect("demo messages are well formed")
        })
        .collect()
}
