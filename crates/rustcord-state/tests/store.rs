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
    // No read state at all, but the channel has messages.
    assert!(store.is_unread(Id(51)));
    // No read state and no messages.
    assert!(!store.is_unread(Id(104)));
    assert!(store.guild_is_unread(Id(GUILD)));
    assert_eq!(store.guild_mention_count(Id(GUILD)), 3);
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
