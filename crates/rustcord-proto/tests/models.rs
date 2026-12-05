use rustcord_proto::Id;
use rustcord_proto::model::{Channel, ChannelKind, Guild, Message, MessageKind, User};
use serde_json::json;

#[test]
fn channel_kind_unknown_value_is_preserved() {
    let kind: ChannelKind = serde_json::from_value(json!(999)).unwrap();
    assert_eq!(kind, ChannelKind::Unknown(999));
    assert_eq!(serde_json::to_value(kind).unwrap(), json!(999));
    let text: ChannelKind = serde_json::from_value(json!(0)).unwrap();
    assert_eq!(text, ChannelKind::GuildText);
}

#[test]
fn user_minimal_and_display_name() {
    let user: User = serde_json::from_value(json!({"id": "1", "username": "ada"})).unwrap();
    assert_eq!(user.id, Id(1));
    assert!(!user.bot);
    assert_eq!(user.display_name(), "ada");

    let user: User = serde_json::from_value(json!({
        "id": "1", "username": "ada", "global_name": "Ada L.", "avatar": null, "bot": true,
        "some_future_field": {"nested": [1, 2, 3]}
    }))
    .unwrap();
    assert_eq!(user.display_name(), "Ada L.");
    assert!(user.bot);
}

#[test]
fn message_ignores_unknown_fields() {
    let msg: Message = serde_json::from_value(json!({
        "id": "10", "channel_id": "20",
        "author": {"id": "1", "username": "ada"},
        "content": "hello", "timestamp": "2026-12-05T00:00:00.000000+00:00",
        "edited_timestamp": null, "type": 0,
        "mentions": [], "mention_everyone": false,
        "attachments": [], "embeds": [],
        "brand_new_feature": {"x": 1}, "flags": 0, "components": []
    }))
    .unwrap();
    assert_eq!(msg.id, Id(10));
    assert_eq!(msg.channel_id, Id(20));
    assert_eq!(msg.content, "hello");
    assert_eq!(msg.kind, MessageKind::Default);
    assert!(msg.edited_timestamp.is_none());
}

#[test]
fn message_missing_optional_fields() {
    let msg: Message = serde_json::from_value(json!({
        "id": "10", "channel_id": "20", "author": {"id": "1", "username": "ada"}
    }))
    .unwrap();
    assert_eq!(msg.content, "");
    assert_eq!(msg.kind, MessageKind::Default);
    assert!(msg.mentions.is_empty());
    assert!(msg.attachments.is_empty());
    assert!(msg.referenced_message.is_none());
}

#[test]
fn message_reply_and_unknown_kind() {
    let msg: Message = serde_json::from_value(json!({
        "id": "11", "channel_id": "20", "author": {"id": "2", "username": "bob"},
        "content": "re", "type": 19,
        "referenced_message": {
            "id": "10", "channel_id": "20", "author": {"id": "1", "username": "ada"}, "content": "hi"
        },
        "attachments": [
            {"id": "5", "filename": "cat.png", "size": 1234, "url": "https://cdn.example/cat.png",
             "content_type": "image/png", "width": 64, "height": 48},
            {"id": "not a snowflake"}
        ],
        "embeds": [{"type": "link", "url": "https://example.com", "title": "Example"}],
        "sticker_items": [{"id": "7", "name": "wave", "format_type": 1}]
    }))
    .unwrap();
    assert_eq!(msg.kind, MessageKind::Reply);
    assert_eq!(msg.referenced_message.as_ref().unwrap().content, "hi");
    assert_eq!(msg.attachments.len(), 1, "malformed attachment is skipped");
    assert_eq!(msg.attachments[0].filename, "cat.png");
    assert_eq!(msg.embeds[0].url.as_deref(), Some("https://example.com"));
    assert_eq!(msg.sticker_items[0].name, "wave");

    let odd: Message = serde_json::from_value(json!({
        "id": "12", "channel_id": "20", "author": {"id": "2", "username": "bob"}, "type": 4242
    }))
    .unwrap();
    assert_eq!(odd.kind, MessageKind::Unknown(4242));
}

#[test]
fn message_null_referenced_message_and_null_arrays() {
    let msg: Message = serde_json::from_value(json!({
        "id": "11", "channel_id": "20", "author": {"id": "2", "username": "bob"},
        "referenced_message": null, "mentions": null, "content": null
    }))
    .unwrap();
    assert!(msg.referenced_message.is_none());
    assert!(msg.mentions.is_empty());
    assert_eq!(msg.content, "");
}

#[test]
fn lenient_vec_skips_bad_elements() {
    let guild: Guild = serde_json::from_value(json!({
        "id": "100", "name": "Rustaceans", "icon": "abc",
        "channels": [
            {"id": "1", "type": 0, "name": "general", "position": 0},
            {"id": {"unexpected": "object"}, "type": 0},
            {"id": "3", "type": 2, "name": "Voice", "position": 1, "parent_id": null},
            "not even an object"
        ]
    }))
    .unwrap();
    assert_eq!(guild.name, "Rustaceans");
    let ids: Vec<Id> = guild.channels.iter().map(|c| c.id).collect();
    assert_eq!(ids, vec![Id(1), Id(3)]);
    assert_eq!(guild.channels[1].kind, ChannelKind::GuildVoice);
}

#[test]
fn guild_with_nested_properties() {
    // User-account payloads may nest guild metadata under `properties`.
    let guild: Guild = serde_json::from_value(json!({
        "id": "100",
        "properties": {"name": "Nested", "icon": "hash", "owner_id": "1"},
        "channels": []
    }))
    .unwrap();
    assert_eq!(guild.name, "Nested");
    assert_eq!(guild.icon.as_deref(), Some("hash"));
}

#[test]
fn guild_unavailable_has_empty_name() {
    let guild: Guild = serde_json::from_value(json!({"id": "100", "unavailable": true})).unwrap();
    assert!(guild.unavailable);
    assert_eq!(guild.name, "");
}

#[test]
fn dm_channel_with_recipients() {
    let ch: Channel = serde_json::from_value(json!({
        "id": "50", "type": 1, "last_message_id": "999",
        "recipients": [{"id": "2", "username": "bob"}]
    }))
    .unwrap();
    assert_eq!(ch.kind, ChannelKind::Dm);
    assert!(ch.guild_id.is_none());
    assert!(ch.name.is_none());
    assert_eq!(ch.last_message_id, Some(Id(999)));
    assert_eq!(ch.recipients[0].username, "bob");
}

#[test]
fn permissions_follow_discord_overwrite_order() {
    use rustcord_proto::model::{Overwrite, OverwriteKind, Permissions, Role};
    let guild = Id(1);
    let role = |id: u64, permissions: u64| Role {
        id: Id(id),
        name: String::new(),
        color: 0,
        position: 0,
        permissions: Permissions(permissions),
        hoist: false,
        icon: None,
        managed: false,
        mentionable: false,
    };
    let ow = |id: u64, kind, allow: u64, deny: u64| Overwrite {
        id: Id(id),
        kind,
        allow: Permissions(allow),
        deny: Permissions(deny),
    };
    let view = Permissions::VIEW_CHANNEL.0;
    let send = Permissions::SEND_MESSAGES.0;
    let roles = [
        role(1, view | send),
        role(5, 0),
        role(6, Permissions::ADMINISTRATOR.0),
    ];

    // @everyone denied, role allows it back, member overwrite denies sending.
    let overwrites = [
        ow(1, OverwriteKind::Role, 0, view),
        ow(5, OverwriteKind::Role, view, 0),
        ow(42, OverwriteKind::Member, 0, send),
    ];
    let with_role = Permissions::compute(guild, None, Id(42), &[Id(5)], &roles, &overwrites);
    assert!(with_role.contains(Permissions::VIEW_CHANNEL));
    assert!(!with_role.contains(Permissions::SEND_MESSAGES));

    let without_role = Permissions::compute(guild, None, Id(43), &[], &roles, &overwrites);
    assert!(!without_role.contains(Permissions::VIEW_CHANNEL));

    // Administrators and the owner bypass overwrites.
    let admin = Permissions::compute(guild, None, Id(43), &[Id(6)], &roles, &overwrites);
    assert!(admin.contains(Permissions::VIEW_CHANNEL));
    let owner = Permissions::compute(guild, Some(Id(43)), Id(43), &[], &roles, &overwrites);
    assert_eq!(owner, Permissions::ALL);
}

#[test]
fn message_with_reactions_embeds_and_integer_nonce() {
    let message: Message = serde_json::from_value(json!({
        "id": "1", "channel_id": "2", "author": {"id": "3", "username": "u"},
        "nonce": 12345,
        "member": {"nick": "N", "roles": ["9"]},
        "reactions": [{"count": 2, "me": true, "emoji": {"id": "7", "name": "blob", "animated": true}}, {"broken": 1}],
        "embeds": [{"type": "rich", "title": "T", "color": 255, "fields": [{"name": "a", "value": "b", "inline": true}],
            "thumbnail": {"url": "https://x/y.png", "width": 10, "height": 20}}],
        "message_reference": {"message_id": "8", "channel_id": "2"}
    }))
    .unwrap();
    assert_eq!(message.nonce.as_deref(), Some("12345"));
    assert_eq!(message.member.unwrap().nick.as_deref(), Some("N"));
    assert_eq!(message.reactions.len(), 1);
    assert!(message.reactions[0].emoji.animated);
    assert_eq!(message.embeds[0].fields[0].value, "b");
    assert_eq!(
        message.embeds[0].thumbnail.as_ref().unwrap().height,
        Some(20)
    );
    assert_eq!(message.message_reference.unwrap().message_id, Some(Id(8)));
}

#[test]
fn an_unreadable_event_does_not_carry_its_contents_into_the_error() {
    use rustcord_proto::gateway::Event;
    let event = Event::from_dispatch(
        "MESSAGE_CREATE",
        serde_json::json!({"id": "not a number at all", "channel_id": "5", "author": "my secret message text"}),
    );
    let Event::Malformed { name, error } = event else {
        panic!("expected a malformed event, got {event:?}");
    };
    assert_eq!(name, "MESSAGE_CREATE");
    assert!(!error.contains("secret"), "{error}");
    assert!(!error.contains("not a number"), "{error}");
    assert!(
        error.contains("invalid type") || error.contains("expected"),
        "{error}"
    );
}

#[test]
fn field_names_stay_in_decode_errors() {
    use rustcord_proto::gateway::Event;
    let event = Event::from_dispatch("VOICE_SERVER_UPDATE", serde_json::json!({"guild_id": "1"}));
    let Event::Malformed { error, .. } = event else {
        panic!("expected a malformed event, got {event:?}");
    };
    assert!(error.contains("token"), "{error}");
}
