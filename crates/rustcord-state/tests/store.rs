use rustcord_proto::Id;
use rustcord_proto::gateway::Event;
use rustcord_proto::model::Message;
use rustcord_state::{Change, MAX_MESSAGES_PER_CHANNEL, Store};
use serde_json::{Value, json};

const ME: u64 = 1;
const OTHER: u64 = 2;
const GUILD: u64 = 100;
const GENERAL: u64 = 101;
const RANDOM: u64 = 102;
const DM: u64 = 50;

fn ev(name: &str, d: Value) -> Event {
    let event = Event::from_dispatch(name, d);
    assert!(
        !matches!(event, Event::Unknown { .. }),
        "fixture for {name} did not parse"
    );
    event
}

fn ready() -> Event {
    ev(
        "READY",
        json!({
            "session_id": "s",
            "user": {"id": ME.to_string(), "username": "me"},
            "guilds": [{
                "id": GUILD.to_string(), "name": "Guild", "icon": "i",
                "channels": [
                    {"id": "103", "type": 2, "name": "voice", "position": 0},
                    {"id": RANDOM.to_string(), "type": 0, "name": "random", "position": 5, "last_message_id": "900"},
                    {"id": GENERAL.to_string(), "type": 0, "name": "general", "position": 1, "last_message_id": "900"},
                    {"id": "104", "type": 0, "name": "also-first", "position": 0}
                ]
            }],
            "private_channels": [
                {"id": DM.to_string(), "type": 1, "last_message_id": "800",
                 "recipients": [{"id": OTHER.to_string(), "username": "bob"}]},
                {"id": "51", "type": 1, "last_message_id": "950",
                 "recipients": [{"id": "3", "username": "eve"}]}
            ],
            "read_state": [
                {"id": GENERAL.to_string(), "last_message_id": "900", "mention_count": 0},
                {"id": RANDOM.to_string(), "last_message_id": "850", "mention_count": 3},
                {"id": DM.to_string(), "last_message_id": "800", "mention_count": 0}
            ]
        }),
    )
}

fn msg_json(id: u64, channel: u64, author: u64) -> Value {
    json!({
        "id": id.to_string(), "channel_id": channel.to_string(),
        "author": {"id": author.to_string(), "username": "u"},
        "content": format!("m{id}")
    })
}

fn msg(id: u64, channel: u64, author: u64) -> Message {
    serde_json::from_value(msg_json(id, channel, author)).unwrap()
}

fn create(id: u64, channel: u64, author: u64) -> Event {
    ev("MESSAGE_CREATE", msg_json(id, channel, author))
}

fn ids(store: &Store, channel: u64) -> Vec<u64> {
    store.messages(Id(channel)).map(|m| m.id.0).collect()
}

/// A store after READY with the general channel opened and showing 901..=903.
fn opened() -> Store {
    let mut store = Store::new();
    store.apply(&ready());
    store.load_latest(
        Id(GENERAL),
        vec![
            msg(903, GENERAL, OTHER),
            msg(901, GENERAL, OTHER),
            msg(902, GENERAL, ME),
        ],
    );
    store
}

#[test]
fn ready_populates_guilds_and_sorts_channels_by_position() {
    let mut store = Store::new();
    let changes = store.apply(&ready());
    assert!(changes.contains(&Change::SelfChanged));
    assert!(changes.contains(&Change::GuildsChanged));
    assert_eq!(store.me().unwrap().username, "me");
    assert_eq!(store.guilds().len(), 1);
    assert_eq!(store.guilds()[0].name, "Guild");

    let names: Vec<&str> = store
        .channels_in(Id(GUILD))
        .iter()
        .map(|c| c.name.as_deref().unwrap())
        .collect();
    assert_eq!(names, vec!["voice", "also-first", "general", "random"]);
    assert_eq!(
        store.channel(Id(GENERAL)).unwrap().guild_id,
        Some(Id(GUILD))
    );

    // DMs: most recently active first.
    let dms: Vec<u64> = store.private_channels().iter().map(|c| c.id.0).collect();
    assert_eq!(dms, vec![51, DM]);
}

#[test]
fn second_ready_replaces_everything() {
    let mut store = opened();
    store.apply(&ev(
        "READY",
        json!({"session_id": "s2", "user": {"id": "1", "username": "me"}}),
    ));
    assert!(store.guilds().is_empty());
    assert!(store.channel(Id(GENERAL)).is_none());
    assert!(ids(&store, GENERAL).is_empty());
}

#[test]
fn load_latest_sorts_and_dedupes() {
    let mut store = Store::new();
    store.apply(&ready());
    let changes = store.load_latest(
        Id(GENERAL),
        vec![
            msg(903, GENERAL, OTHER),
            msg(901, GENERAL, OTHER),
            msg(903, GENERAL, OTHER),
        ],
    );
    assert_eq!(changes, vec![Change::MessagesChanged(Id(GENERAL))]);
    assert_eq!(ids(&store, GENERAL), vec![901, 903]);
    assert!(
        store
            .load_latest(Id(9999), vec![msg(1, 9999, OTHER)])
            .is_empty()
    );
}

#[test]
fn message_create_appends_in_order() {
    let mut store = opened();
    let changes = store.apply(&create(905, GENERAL, OTHER));
    assert!(changes.contains(&Change::MessagesChanged(Id(GENERAL))));
    // An older message delivered late lands in its place.
    store.apply(&create(904, GENERAL, OTHER));
    assert_eq!(ids(&store, GENERAL), vec![901, 902, 903, 904, 905]);
    assert_eq!(
        store.channel(Id(GENERAL)).unwrap().last_message_id,
        Some(Id(905))
    );
}

#[test]
fn duplicate_message_ignored() {
    let mut store = opened();
    store.apply(&create(905, GENERAL, OTHER));
    let changes = store.apply(&create(905, GENERAL, OTHER));
    assert!(!changes.contains(&Change::MessagesChanged(Id(GENERAL))));
    assert_eq!(ids(&store, GENERAL), vec![901, 902, 903, 905]);
}

#[test]
fn message_for_unopened_channel_is_not_buffered() {
    let mut store = Store::new();
    store.apply(&ready());
    let changes = store.apply(&create(905, RANDOM, OTHER));
    assert_eq!(changes, vec![Change::UnreadChanged(Id(RANDOM))]);
    assert!(ids(&store, RANDOM).is_empty());
    assert_eq!(
        store.channel(Id(RANDOM)).unwrap().last_message_id,
        Some(Id(905))
    );
}

#[test]
fn message_for_unknown_channel_ignored() {
    let mut store = opened();
    assert!(store.apply(&create(905, 424242, OTHER)).is_empty());
    assert!(
        store
            .apply(&ev(
                "MESSAGE_DELETE",
                json!({"id": "1", "channel_id": "424242"})
            ))
            .is_empty()
    );
    assert!(
        store
            .apply(&ev(
                "MESSAGE_UPDATE",
                json!({"id": "1", "channel_id": "424242", "content": "x"})
            ))
            .is_empty()
    );
    assert!(
        store
            .apply(&ev(
                "MESSAGE_ACK",
                json!({"channel_id": "424242", "message_id": "1"})
            ))
            .is_empty()
    );
}

#[test]
fn buffer_evicts_oldest() {
    let mut store = opened();
    let extra = MAX_MESSAGES_PER_CHANNEL as u64;
    for id in 1000..1000 + extra {
        store.apply(&create(id, GENERAL, OTHER));
    }
    let buffered = ids(&store, GENERAL);
    assert_eq!(buffered.len(), MAX_MESSAGES_PER_CHANNEL);
    assert_eq!(buffered[0], 1000);
    assert_eq!(*buffered.last().unwrap(), 1000 + extra - 1);
    assert!(store.has_older(Id(GENERAL)));
}

#[test]
fn update_and_delete() {
    let mut store = opened();
    let changes = store.apply(&ev(
        "MESSAGE_UPDATE",
        json!({"id": "902", "channel_id": GENERAL.to_string(), "content": "edited",
               "edited_timestamp": "2026-12-05T00:00:00+00:00"}),
    ));
    assert_eq!(changes, vec![Change::MessagesChanged(Id(GENERAL))]);
    let edited = store
        .messages(Id(GENERAL))
        .find(|m| m.id == Id(902))
        .unwrap();
    assert_eq!(edited.content, "edited");
    assert!(edited.edited_timestamp.is_some());

    // An embed-only update must not erase the content.
    store.apply(&ev(
        "MESSAGE_UPDATE",
        json!({"id": "902", "channel_id": GENERAL.to_string(), "embeds": [{"url": "https://x.example"}]}),
    ));
    let updated = store
        .messages(Id(GENERAL))
        .find(|m| m.id == Id(902))
        .unwrap();
    assert_eq!(updated.content, "edited");
    assert_eq!(updated.embeds.len(), 1);

    let changes = store.apply(&ev(
        "MESSAGE_DELETE",
        json!({"id": "902", "channel_id": GENERAL.to_string()}),
    ));
    assert_eq!(changes, vec![Change::MessagesChanged(Id(GENERAL))]);
    assert_eq!(ids(&store, GENERAL), vec![901, 903]);
}

#[test]
fn update_for_evicted_message_ignored() {
    let mut store = opened();
    assert!(
        store
            .apply(&ev(
                "MESSAGE_UPDATE",
                json!({"id": "5", "channel_id": GENERAL.to_string(), "content": "x"})
            ))
            .is_empty()
    );
    assert!(
        store
            .apply(&ev(
                "MESSAGE_DELETE",
                json!({"id": "5", "channel_id": GENERAL.to_string()})
            ))
            .is_empty()
    );
    assert_eq!(ids(&store, GENERAL), vec![901, 902, 903]);
}

#[test]
fn unread_from_ready() {
    let mut store = Store::new();
    store.apply(&ready());
    assert!(!store.is_unread(Id(GENERAL)));
    assert!(store.is_unread(Id(RANDOM)));
    assert_eq!(store.mention_count(Id(RANDOM)), 3);
    assert!(!store.is_unread(Id(DM)));
    // A DM without a read state has nothing counted: it is not unread.
    assert!(!store.is_unread(Id(51)));
    // No read state and no messages.
    assert!(!store.is_unread(Id(104)));
    assert!(store.guild_is_unread(Id(GUILD)));
    assert_eq!(store.guild_mention_count(Id(GUILD)), 3);
}

#[test]
fn unread_channels_lists_private_ones_first() {
    let mut store = Store::new();
    store.apply(&ready());
    store.apply(&create(960, 51, 3));
    assert_eq!(store.unread_channels(), vec![Id(51), Id(RANDOM)]);
}

#[test]
fn unread_set_and_cleared_by_ack() {
    let mut store = Store::new();
    store.apply(&ready());
    let changes = store.apply(&create(905, GENERAL, OTHER));
    assert!(changes.contains(&Change::UnreadChanged(Id(GENERAL))));
    assert!(store.is_unread(Id(GENERAL)));

    let changes = store.apply(&ev(
        "MESSAGE_ACK",
        json!({"channel_id": GENERAL.to_string(), "message_id": "905"}),
    ));
    assert_eq!(changes, vec![Change::UnreadChanged(Id(GENERAL))]);
    assert!(!store.is_unread(Id(GENERAL)));

    store.apply(&ev(
        "MESSAGE_ACK",
        json!({"channel_id": RANDOM.to_string(), "message_id": "900"}),
    ));
    assert!(!store.is_unread(Id(RANDOM)));
    assert_eq!(store.mention_count(Id(RANDOM)), 0);
    assert!(!store.guild_is_unread(Id(GUILD)));
}

#[test]
fn own_message_does_not_make_channel_unread() {
    let mut store = Store::new();
    store.apply(&ready());
    store.apply(&create(905, GENERAL, ME));
    assert!(!store.is_unread(Id(GENERAL)));
}

#[test]
fn live_mentions_are_counted() {
    let mut store = Store::new();
    store.apply(&ready());
    let mut mention = msg_json(905, GENERAL, OTHER);
    mention["mentions"] = json!([{"id": ME.to_string(), "username": "me"}]);
    store.apply(&ev("MESSAGE_CREATE", mention));
    let mut everyone = msg_json(906, GENERAL, OTHER);
    everyone["mention_everyone"] = json!(true);
    store.apply(&ev("MESSAGE_CREATE", everyone));
    store.apply(&create(907, GENERAL, OTHER));
    assert_eq!(store.mention_count(Id(GENERAL)), 2);
}

#[test]
fn prepend_older_page() {
    let mut store = opened();
    let changes = store.prepend_older(
        Id(GENERAL),
        vec![
            msg(899, GENERAL, OTHER),
            msg(898, GENERAL, OTHER),
            msg(901, GENERAL, OTHER),
        ],
    );
    assert_eq!(changes, vec![Change::MessagesChanged(Id(GENERAL))]);
    assert_eq!(ids(&store, GENERAL), vec![898, 899, 901, 902, 903]);
    assert!(store.is_at_latest(Id(GENERAL)));
}

#[test]
fn scrolling_far_back_drops_the_newest_and_pauses_live_appends() {
    let mut store = opened();
    let page: Vec<Message> = (1..=MAX_MESSAGES_PER_CHANNEL as u64)
        .map(|id| msg(id, GENERAL, OTHER))
        .collect();
    store.prepend_older(Id(GENERAL), page);
    let buffered = ids(&store, GENERAL);
    assert_eq!(buffered.len(), MAX_MESSAGES_PER_CHANNEL);
    assert_eq!(buffered[0], 1);
    assert!(!store.is_at_latest(Id(GENERAL)));

    // A live message would leave a gap, so it is not appended...
    let changes = store.apply(&create(905, GENERAL, OTHER));
    assert!(!changes.contains(&Change::MessagesChanged(Id(GENERAL))));
    assert!(!ids(&store, GENERAL).contains(&905));
    // ...but the channel still knows about it.
    assert_eq!(
        store.channel(Id(GENERAL)).unwrap().last_message_id,
        Some(Id(905))
    );

    // Jumping back to the present reloads the newest page.
    store.load_latest(Id(GENERAL), vec![msg(905, GENERAL, OTHER)]);
    assert!(store.is_at_latest(Id(GENERAL)));
    assert_eq!(ids(&store, GENERAL), vec![905]);
}

#[test]
fn channel_lifecycle() {
    let mut store = opened();
    let changes = store.apply(&ev(
        "CHANNEL_CREATE",
        json!({"id": "110", "type": 0, "name": "new", "position": 2, "guild_id": GUILD.to_string()}),
    ));
    assert_eq!(changes, vec![Change::ChannelsChanged(Some(Id(GUILD)))]);
    let names: Vec<&str> = store
        .channels_in(Id(GUILD))
        .iter()
        .map(|c| c.name.as_deref().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["voice", "also-first", "general", "new", "random"]
    );

    // An update without last_message_id keeps the known one.
    store.apply(&ev(
        "CHANNEL_UPDATE",
        json!({"id": GENERAL.to_string(), "type": 0, "name": "renamed", "position": 1, "guild_id": GUILD.to_string()}),
    ));
    let general = store.channel(Id(GENERAL)).unwrap();
    assert_eq!(general.name.as_deref(), Some("renamed"));
    assert_eq!(general.last_message_id, Some(Id(900)));

    let changes = store.apply(&ev(
        "CHANNEL_DELETE",
        json!({"id": GENERAL.to_string(), "type": 0, "guild_id": GUILD.to_string()}),
    ));
    assert_eq!(changes, vec![Change::ChannelsChanged(Some(Id(GUILD)))]);
    assert!(store.channel(Id(GENERAL)).is_none());
    assert!(ids(&store, GENERAL).is_empty());
    assert!(!store.is_unread(Id(GENERAL)));

    let changes = store.apply(&ev(
        "CHANNEL_CREATE",
        json!({"id": "60", "type": 1, "recipients": [{"id": "9", "username": "zed"}]}),
    ));
    assert_eq!(changes, vec![Change::ChannelsChanged(None)]);
    assert_eq!(store.private_channels().len(), 3);
}

#[test]
fn guild_lifecycle() {
    let mut store = opened();
    store.apply(&ev(
        "GUILD_CREATE",
        json!({"id": "200", "name": "Second", "channels": [{"id": "201", "type": 0, "name": "a"}]}),
    ));
    assert_eq!(store.guilds().len(), 2);
    assert_eq!(store.channel(Id(201)).unwrap().guild_id, Some(Id(200)));

    // An outage keeps the guild but marks it.
    store.apply(&ev(
        "GUILD_DELETE",
        json!({"id": "200", "unavailable": true}),
    ));
    assert!(
        store
            .guilds()
            .iter()
            .find(|g| g.id == Id(200))
            .unwrap()
            .unavailable
    );
    assert!(store.channel(Id(201)).is_some());

    // It comes back with fresh data.
    store.apply(&ev(
        "GUILD_CREATE",
        json!({"id": "200", "name": "Second", "channels": [{"id": "202", "type": 0, "name": "b"}]}),
    ));
    assert_eq!(store.guilds().len(), 2);
    assert!(
        !store
            .guilds()
            .iter()
            .find(|g| g.id == Id(200))
            .unwrap()
            .unavailable
    );
    assert!(store.channel(Id(201)).is_none());
    assert!(store.channel(Id(202)).is_some());

    // Leaving removes it and everything in it.
    let changes = store.apply(&ev("GUILD_DELETE", json!({"id": GUILD.to_string()})));
    assert_eq!(changes, vec![Change::GuildsChanged]);
    assert_eq!(store.guilds().len(), 1);
    assert!(store.channel(Id(GENERAL)).is_none());
    assert!(ids(&store, GENERAL).is_empty());
}

// ----- People, permissions, reactions, typing, voice -----

fn rich_ready() -> Event {
    ev(
        "READY",
        json!({
            "session_id": "s",
            "user": {"id": ME.to_string(), "username": "me"},
            "users": [{"id": "2", "username": "bob", "global_name": "Bob"}],
            "guilds": [{
                "id": "100", "properties": {"name": "Guild", "owner_id": "9"},
                "roles": [
                    {"id": "100", "name": "@everyone", "permissions": "3072", "position": 0},
                    {"id": "7", "name": "Mods", "permissions": "0", "position": 2, "color": 255, "hoist": true},
                    {"id": "8", "name": "Red", "permissions": "0", "position": 1, "color": 16711680}
                ],
                "channels": [
                    {"id": "101", "type": 0, "name": "general", "last_message_id": "900"},
                    {"id": "102", "type": 0, "name": "mods-only", "last_message_id": "900", "permission_overwrites": [
                        {"id": "100", "type": 0, "allow": "0", "deny": "1024"},
                        {"id": "7", "type": 0, "allow": "1024", "deny": "0"}]},
                    {"id": "105", "type": 0, "name": "read-only", "permission_overwrites": [
                        {"id": "100", "type": 0, "allow": "0", "deny": "2048"}]}
                ],
                "threads": [{"id": "201", "type": 11, "name": "a thread", "parent_id": "101"}]
            }],
            "merged_members": [[{"user_id": "1", "roles": []}]],
            "private_channels": [{"id": "50", "type": 1, "recipient_ids": ["2"], "last_message_id": "800"}],
            "relationships": [{"id": "2", "type": 1, "user_id": "2"}],
            "user_guild_settings": {"entries": [{"guild_id": "100", "message_notifications": 1,
                "channel_overrides": [{"channel_id": "105", "muted": true}]}]},
            "read_state": {"entries": [
                {"id": "101", "last_message_id": "900"}, {"id": "102", "last_message_id": "1"},
                {"id": "50", "last_message_id": "800"}]}
        }),
    )
}

fn live(id: u64, channel: u64, author: u64, extra: Value) -> Event {
    let mut d = json!({
        "id": id.to_string(), "channel_id": channel.to_string(),
        "author": {"id": author.to_string(), "username": format!("user{author}")},
        "content": "hi", "timestamp": "2026-01-01T00:00:00Z"
    });
    for (key, value) in extra.as_object().unwrap() {
        d[key] = value.clone();
    }
    ev("MESSAGE_CREATE", d)
}

#[test]
fn channel_visibility_follows_own_roles() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    assert!(store.can_view(Id(101)));
    assert!(!store.can_view(Id(102)));
    assert!(store.can_send(Id(101)));
    assert!(!store.can_send(Id(105)));
    // A hidden channel must not light up the server.
    assert!(!store.guild_is_unread(Id(100)));

    let changes = store.apply(&ev(
        "GUILD_MEMBER_UPDATE",
        json!({"guild_id": "100", "user": {"id": "1", "username": "me"}, "roles": ["7"], "nick": "Boss"}),
    ));
    assert!(changes.contains(&Change::ChannelsChanged(Some(Id(100)))));
    assert!(store.can_view(Id(102)));
    assert!(store.guild_is_unread(Id(100)));
    assert_eq!(store.display_name(Some(Id(100)), Id(1)), Some("Boss"));
    assert_eq!(store.member_color(Id(100), Id(1)), Some(255));
}

#[test]
fn dedupe_ready_resolves_dm_recipient_and_threads() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    let dms = store.private_channels();
    assert_eq!(dms[0].recipients[0].display_name(), "Bob");
    assert_eq!(store.relationships().len(), 1);
    assert_eq!(
        store.threads_in(Id(101))[0].name.as_deref(),
        Some("a thread")
    );
    // Threads are not listed as ordinary channels.
    assert!(store.channels_in(Id(100)).iter().all(|c| c.id != Id(201)));
    // Threads inherit permissions from their parent.
    assert!(store.can_view(Id(201)));
}

#[test]
fn reactions_are_tracked_on_buffered_messages() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    store.load_latest(Id(101), Vec::new());
    store.apply(&live(1000, 101, 2, json!({})));
    let react = |name: &str, user: u64, emoji: &str| {
        ev(
            name,
            json!({"user_id": user.to_string(), "channel_id": "101", "message_id": "1000",
                "emoji": {"id": null, "name": emoji}}),
        )
    };
    store.apply(&react("MESSAGE_REACTION_ADD", 2, "👍"));
    let changes = store.apply(&react("MESSAGE_REACTION_ADD", 1, "👍"));
    assert_eq!(changes, vec![Change::MessagesChanged(Id(101))]);
    let reactions = store.messages(Id(101)).next().unwrap().reactions.clone();
    assert_eq!((reactions[0].count, reactions[0].me), (2, true));

    store.apply(&react("MESSAGE_REACTION_REMOVE", 1, "👍"));
    store.apply(&react("MESSAGE_REACTION_REMOVE", 2, "👍"));
    assert!(store.messages(Id(101)).next().unwrap().reactions.is_empty());
}

#[test]
fn typing_expires_and_ends_when_the_user_sends() {
    use std::time::{Duration, Instant};
    let mut store = Store::new();
    store.apply(&rich_ready());
    let typing = |user: u64| {
        ev(
            "TYPING_START",
            json!({"channel_id": "101", "user_id": user.to_string(), "timestamp": 1}),
        )
    };
    assert_eq!(
        store.apply(&typing(2)),
        vec![Change::TypingChanged(Id(101))]
    );
    store.apply(&typing(1));
    let now = Instant::now();
    assert_eq!(
        store.typing_users(Id(101), now),
        vec![Id(2)],
        "own typing is hidden"
    );
    assert!(
        store
            .typing_users(Id(101), now + Duration::from_secs(11))
            .is_empty()
    );

    let changes = store.apply(&live(1001, 101, 2, json!({})));
    assert!(changes.contains(&Change::TypingChanged(Id(101))));
    assert!(store.typing_users(Id(101), Instant::now()).is_empty());
}

#[test]
fn notifications_respect_settings_mentions_and_dms() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    let message = |event: Event| match event {
        Event::MessageCreate(message) => *message,
        _ => unreachable!(),
    };
    // Server is set to mentions only.
    assert!(!store.should_notify(&message(live(1, 101, 2, json!({})))));
    assert!(store.should_notify(&message(live(
        2,
        101,
        2,
        json!({"mentions": [{"id": "1", "username": "me"}]})
    ))));
    // Muted channel stays silent even when mentioned.
    assert!(!store.should_notify(&message(live(3, 105, 2, json!({"mention_everyone": true})))));
    // DMs always notify, own messages never.
    assert!(store.should_notify(&message(live(4, 50, 2, json!({})))));
    assert!(!store.should_notify(&message(live(5, 50, 1, json!({})))));

    // A DM counts as a mention for the badge.
    store.apply(&live(1002, 50, 2, json!({})));
    assert_eq!(store.mention_count(Id(50)), 1);
}

#[test]
fn passive_update_marks_channels_unread() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    assert!(!store.is_unread(Id(101)));
    let changes = store.apply(&ev(
        "PASSIVE_UPDATE_V2",
        json!({"guild_id": "100", "updated_channels": [{"id": "101", "last_message_id": "950"}],
            "updated_voice_states": [{"user_id": "2", "channel_id": "101", "session_id": "x"}],
            "removed_voice_states": [], "updated_members": []}),
    ));
    assert!(changes.contains(&Change::UnreadChanged(Id(101))));
    assert!(store.is_unread(Id(101)));
    assert_eq!(store.voice_states_in(Id(101)).len(), 1);

    store.apply(&ev(
        "VOICE_STATE_UPDATE",
        json!({"guild_id": "100", "user_id": "2", "channel_id": null, "session_id": "x"}),
    ));
    assert!(store.voice_states_in(Id(101)).is_empty());
}

#[test]
fn member_list_sync_and_incremental_ops() {
    use rustcord_state::MemberRow;
    let mut store = Store::new();
    store.apply(&rich_ready());
    let member = |id: u64| {
        json!({"member": {"user": {"id": id.to_string(), "username": format!("u{id}")}, "roles": [],
        "presence": {"user": {"id": id.to_string()}, "status": "online"}}})
    };
    store.apply(&ev(
        "GUILD_MEMBER_LIST_UPDATE",
        json!({"guild_id": "100", "id": "everyone", "member_count": 3, "online_count": 2,
            "groups": [{"id": "online", "count": 2}],
            "ops": [{"op": "SYNC", "range": [0, 99], "items": [
                {"group": {"id": "online", "count": 2}}, member(2), member(3)]}]}),
    ));
    let changes = store.apply(&ev(
        "GUILD_MEMBER_LIST_UPDATE",
        json!({"guild_id": "100", "id": "everyone", "member_count": 3, "online_count": 2, "groups": [],
            "ops": [{"op": "DELETE", "index": 1}, {"op": "INSERT", "index": 2, "item": member(4)},
                {"op": "UPDATE", "index": 0, "item": {"group": {"id": "online", "count": 2}}},
                {"op": "DELETE", "index": 99}]}),
    ));
    assert_eq!(changes, vec![Change::MemberListChanged(Id(100))]);
    let list = store.member_list(Id(100)).unwrap();
    assert_eq!(
        list.rows,
        vec![
            MemberRow::Group {
                id: "online".into(),
                count: 2
            },
            MemberRow::Member(Id(3)),
            MemberRow::Member(Id(4)),
        ]
    );
    assert_eq!(store.display_name(Some(Id(100)), Id(4)), Some("u4"));
    assert_eq!(
        store.user_status(Id(4)),
        rustcord_proto::model::Status::Online
    );
}

#[test]
fn window_from_the_middle_does_not_take_live_messages() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    // The channel's newest message is 900; this page ends before it.
    let page: Vec<Message> = (10..20).map(|id| msg(id, 101, 2)).collect();
    store.load_window(Id(101), page);
    assert!(!store.is_at_latest(Id(101)));
    store.apply(&live(1000, 101, 2, json!({})));
    assert_eq!(store.messages(Id(101)).count(), 10);

    let page: Vec<Message> = (895..=900).map(|id| msg(id, 101, 2)).collect();
    store.load_window(Id(101), page);
    assert!(
        store.is_at_latest(Id(101))
            || store.channel(Id(101)).unwrap().last_message_id > Some(Id(900))
    );
    assert_eq!(store.last_read(Id(101)), Some(Id(900)));
}

#[test]
fn a_full_user_cache_never_forgets_who_the_user_is() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    store.apply(&ev(
        "GUILD_MEMBER_UPDATE",
        json!({"guild_id": "100", "user": {"id": "1", "username": "me"}, "roles": ["7"]}),
    ));
    assert!(store.can_view(Id(102)));
    // A long session meets more people than the cache holds.
    for author in 0..20_001u64 {
        store.apply(&create(1_000_000 + author, 101, 10_000 + author));
    }
    assert!(store.can_view(Id(102)), "own roles were forgotten");
    assert_eq!(store.me().map(|me| me.username.as_str()), Some("me"));
}

#[test]
fn someone_going_offline_is_not_remembered_forever() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    let presence = |status: &str| {
        ev(
            "PRESENCE_UPDATE",
            json!({"user": {"id": "77"}, "status": status}),
        )
    };
    store.apply(&presence("online"));
    assert_eq!(store.presence_count(), 1 + store_presences_at_ready());
    store.apply(&presence("offline"));
    assert_eq!(store.presence_count(), store_presences_at_ready());
}

fn store_presences_at_ready() -> usize {
    let mut store = Store::new();
    store.apply(&rich_ready());
    store.presence_count()
}

#[test]
fn a_member_list_for_other_channels_replaces_the_old_one() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    let member = |id: u64| {
        json!({"member": {"user": {"id": id.to_string(), "username": format!("u{id}")}, "roles": [],
        "presence": {"user": {"id": id.to_string()}, "status": "online"}}})
    };
    let sync = |list: &str, items: Vec<Value>| {
        ev(
            "GUILD_MEMBER_LIST_UPDATE",
            json!({"guild_id": "100", "id": list, "member_count": 3, "online_count": 2, "groups": [],
                "ops": [{"op": "SYNC", "range": [0, 99], "items": items}]}),
        )
    };
    store.apply(&sync("a", vec![member(2), member(3), member(4)]));
    assert_eq!(store.member_list(Id(100)).unwrap().rows.len(), 3);
    // Another channel has another list, and it is shorter.
    store.apply(&sync("b", vec![member(2)]));
    assert_eq!(store.member_list(Id(100)).unwrap().rows.len(), 1);
    // A fresh sync of the same list also drops what it no longer holds.
    store.apply(&sync("b", vec![]));
    assert_eq!(store.member_list(Id(100)).unwrap().rows.len(), 0);
    // Incremental changes meant for a list that is not shown are ignored.
    store.apply(&ev(
        "GUILD_MEMBER_LIST_UPDATE",
        json!({"guild_id": "100", "id": "a", "member_count": 3, "online_count": 2, "groups": [],
            "ops": [{"op": "INSERT", "index": 0, "item": member(9)}]}),
    ));
    assert_eq!(store.member_list(Id(100)).unwrap().rows.len(), 0);
}

#[test]
fn managing_needs_known_permissions_and_a_higher_role() {
    use rustcord_proto::model::Permissions;
    let mut store = Store::new();
    // Nothing is offered while nothing is known.
    assert!(!store.may(Id(100), None, Permissions::MANAGE_CHANNELS));
    store.apply(&rich_ready());
    assert!(!store.may(Id(100), None, Permissions::MANAGE_CHANNELS));
    assert!(!store.outranks(Id(100), Id(2)));
    assert!(store.assignable_roles(Id(100)).is_empty());

    // The Mods role gains "manage channels", "kick" and "manage roles".
    store.apply(&ev(
        "GUILD_ROLE_UPDATE",
        json!({"guild_id": "100", "role": {"id": "7", "name": "Mods", "permissions": "268435474", "position": 2}}),
    ));
    store.apply(&ev(
        "GUILD_MEMBER_UPDATE",
        json!({"guild_id": "100", "user": {"id": "1", "username": "me"}, "roles": ["7"]}),
    ));
    store.apply(&ev(
        "GUILD_MEMBER_UPDATE",
        json!({"guild_id": "100", "user": {"id": "2", "username": "bob"}, "roles": ["8"],
            "communication_disabled_until": "2030-01-01T00:00:00+00:00"}),
    ));
    store.apply(&ev(
        "GUILD_MEMBER_UPDATE",
        json!({"guild_id": "100", "user": {"id": "3", "username": "eve"}, "roles": ["7"]}),
    ));
    assert!(store.may(Id(100), None, Permissions::MANAGE_CHANNELS));
    assert!(store.may(Id(100), Some(Id(101)), Permissions::MANAGE_CHANNELS));
    assert!(store.may(Id(100), None, Permissions::KICK_MEMBERS));
    assert!(!store.may(Id(100), None, Permissions::BAN_MEMBERS));
    // A lower role is outranked; an equal one, the owner and oneself are not.
    assert!(store.outranks(Id(100), Id(2)));
    assert!(!store.outranks(Id(100), Id(3)));
    assert!(!store.outranks(Id(100), Id(9)));
    assert!(!store.outranks(Id(100), Id(1)));
    let roles: Vec<u64> = store
        .assignable_roles(Id(100))
        .iter()
        .map(|r| r.id.0)
        .collect();
    assert_eq!(roles, [8]);
    // One's own highest role is shown but not changed; `@everyone` is.
    let editing: Vec<(u64, bool)> = store
        .roles_for_editing(Id(100))
        .iter()
        .map(|(role, editable)| (role.id.0, *editable))
        .collect();
    assert_eq!(editing, [(7, false), (8, true), (100, true)]);
    assert_eq!(
        store
            .member(Id(100), Id(2))
            .unwrap()
            .timed_out_until
            .as_deref(),
        Some("2030-01-01T00:00:00+00:00")
    );
}

#[test]
fn slow_mode_spares_those_who_manage() {
    let mut store = Store::new();
    store.apply(&rich_ready());
    assert_eq!(store.slowmode(Id(101)), 0);
    store.apply(&ev(
        "CHANNEL_UPDATE",
        json!({"id": "101", "type": 0, "guild_id": "100", "name": "general", "rate_limit_per_user": 30}),
    ));
    assert_eq!(store.slowmode(Id(101)), 30);
    assert_eq!(store.slowmode(Id(999)), 0);
    // "Manage messages" (8192) lifts it.
    store.apply(&ev(
        "GUILD_ROLE_UPDATE",
        json!({"guild_id": "100", "role": {"id": "7", "name": "Mods", "permissions": "8192", "position": 2}}),
    ));
    store.apply(&ev(
        "GUILD_MEMBER_UPDATE",
        json!({"guild_id": "100", "user": {"id": "1", "username": "me"}, "roles": ["7"]}),
    ));
    assert_eq!(store.slowmode(Id(101)), 0);
}

#[test]
fn the_message_log_keeps_deleted_and_edited_messages() {
    let mut store = opened();
    store.set_message_log(true);
    store.apply(&ev(
        "MESSAGE_UPDATE",
        json!({"id": "902", "channel_id": GENERAL.to_string(), "content": "second"}),
    ));
    store.apply(&ev(
        "MESSAGE_UPDATE",
        json!({"id": "902", "channel_id": GENERAL.to_string(), "content": "third"}),
    ));
    // An update that does not change the text adds nothing.
    store.apply(&ev(
        "MESSAGE_UPDATE",
        json!({"id": "902", "channel_id": GENERAL.to_string(), "content": "third", "pinned": true}),
    ));
    assert_eq!(store.earlier_texts(Id(902)), ["m902", "second"]);

    let changes = store.apply(&ev(
        "MESSAGE_DELETE",
        json!({"id": "902", "channel_id": GENERAL.to_string()}),
    ));
    assert_eq!(changes, vec![Change::MessagesChanged(Id(GENERAL))]);
    assert_eq!(ids(&store, GENERAL), vec![901, 902, 903]);
    assert!(store.is_deleted(Id(902)));
    assert!(!store.is_deleted(Id(901)));
    // A message that was never loaded is not logged.
    let changes = store.apply(&ev(
        "MESSAGE_DELETE",
        json!({"id": "5", "channel_id": GENERAL.to_string()}),
    ));
    assert!(changes.is_empty());
    store.apply(&ev(
        "MESSAGE_DELETE_BULK",
        json!({"ids": ["901"], "channel_id": GENERAL.to_string()}),
    ));
    assert!(store.is_deleted(Id(901)));

    // Turning the log off forgets everything it kept.
    store.set_message_log(false);
    assert_eq!(ids(&store, GENERAL), vec![903]);
    assert!(store.earlier_texts(Id(902)).is_empty());
    assert!(!store.is_deleted(Id(902)));
}

#[test]
fn a_dm_is_unread_by_its_count_not_by_its_newest_message() {
    let mut store = Store::new();
    store.apply(&ready());
    // The user answered from another device: the newest message is their
    // own and the read marker stayed behind it.
    store.apply(&ev(
        "CHANNEL_UPDATE",
        json!({"id": DM.to_string(), "type": 1, "last_message_id": "990",
               "recipients": [{"id": OTHER.to_string(), "username": "bob"}]}),
    ));
    assert!(!store.is_unread(Id(DM)));
    assert!(store.unread_channels().iter().all(|id| *id != Id(DM)));

    // A message of the other person makes it unread, reading it clears it.
    store.apply(&create(1001, DM, OTHER));
    assert!(store.is_unread(Id(DM)));
    assert_eq!(store.mention_count(Id(DM)), 1);
    store.apply(&ev(
        "MESSAGE_ACK",
        json!({"channel_id": DM.to_string(), "message_id": "1001", "mention_count": 0}),
    ));
    assert!(!store.is_unread(Id(DM)));

    // The user's own message announces nothing.
    store.apply(&create(1002, DM, ME));
    assert!(!store.is_unread(Id(DM)));

    // The same in a DM that never had a read state.
    store.apply(&create(1003, 51, 3));
    assert!(store.is_unread(Id(51)));
}

#[test]
fn the_server_bar_follows_the_account_settings() {
    use rustcord_proto::folders::{GuildFolder, GuildFolders};

    let guild = |id: u64| json!({"id": id.to_string(), "name": format!("g{id}"), "channels": []});
    let settings = GuildFolders::new(vec![
        GuildFolder::single(Id(30)),
        GuildFolder::folder(
            7,
            Some("F".into()),
            Some(0xFF0000),
            vec![Id(10), Id(99), Id(20)],
        ),
    ]);
    let mut store = Store::new();
    store.apply(&ev(
        "READY",
        json!({
            "session_id": "s",
            "user": {"id": ME.to_string(), "username": "me"},
            // Not in the order of the bar; 40 and 50 are not placed yet.
            "guilds": [guild(10), guild(40), guild(20), guild(30), guild(50)],
            "user_settings_proto": settings.to_settings_proto()
        }),
    ));
    let bar = store.arrangement();
    let ids: Vec<Vec<u64>> = bar
        .iter()
        .map(|f| f.guild_ids.iter().map(|id| id.0).collect())
        .collect();
    // New servers on top, newest first; the unknown server 99 keeps its
    // place in the folder so that writing the order back does not lose it.
    assert_eq!(ids, [vec![50], vec![40], vec![30], vec![10, 99, 20]]);
    assert_eq!(bar[3].id, Some(7));
    assert_eq!(bar[3].name.as_deref(), Some("F"));

    // A change made on another device arrives while running.
    let changed = GuildFolders::new(vec![
        GuildFolder::single(Id(50)),
        GuildFolder::single(Id(40)),
        GuildFolder::single(Id(10)),
        GuildFolder::single(Id(20)),
        GuildFolder::single(Id(30)),
    ]);
    let changes = store.apply(&ev(
        "USER_SETTINGS_PROTO_UPDATE",
        json!({"settings": {"type": 1, "proto": changed.to_settings_proto()}, "partial": true}),
    ));
    assert_eq!(changes, [Change::GuildsChanged]);
    let ids: Vec<u64> = store
        .arrangement()
        .iter()
        .map(|f| f.guild_ids[0].0)
        .collect();
    assert_eq!(ids, [50, 40, 10, 20, 30]);
}

#[test]
fn without_settings_the_servers_keep_the_order_they_came_in() {
    let mut store = Store::new();
    store.apply(&ready());
    let ids: Vec<u64> = store
        .arrangement()
        .iter()
        .map(|f| f.guild_ids[0].0)
        .collect();
    assert_eq!(ids, [GUILD]);
}
