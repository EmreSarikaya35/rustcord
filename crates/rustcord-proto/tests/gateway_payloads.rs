use rustcord_proto::Id;
use rustcord_proto::client::ClientProperties;
use rustcord_proto::gateway::{Event, Identify, Incoming, Listening, Opcode, Outgoing, StreamKey};
use serde_json::{Value, json};

fn identify() -> Identify {
    Identify::new("secret-token", ClientProperties::default())
}

#[test]
fn hello_parses_heartbeat_interval() {
    let frame =
        Incoming::parse(r#"{"op":10,"d":{"heartbeat_interval":41250},"s":null,"t":null}"#).unwrap();
    assert_eq!(frame.op, Opcode::Hello);
    assert_eq!(frame.heartbeat_interval_ms(), Some(41250));
    assert_eq!(frame.s, None);
}

#[test]
fn frame_without_optional_keys_parses() {
    let frame = Incoming::parse(r#"{"op":11}"#).unwrap();
    assert_eq!(frame.op, Opcode::HeartbeatAck);
    assert_eq!(frame.d, Value::Null);
}

#[test]
fn unknown_opcode() {
    let frame = Incoming::parse(r#"{"op":77,"d":{}}"#).unwrap();
    assert_eq!(frame.op, Opcode::Unknown(77));
}

#[test]
fn malformed_frame_is_an_error_not_a_panic() {
    assert!(Incoming::parse("not json").is_err());
    assert!(Incoming::parse(r#"{"d":{}}"#).is_err());
    assert!(Incoming::parse(r#"[1,2,3]"#).is_err());
}

#[test]
fn identify_looks_like_the_official_web_client() {
    let json: Value = serde_json::from_str(&Outgoing::Identify(identify()).to_json()).unwrap();
    assert_eq!(json["op"], 2);
    let d = &json["d"];
    assert_eq!(d["token"], "secret-token");
    assert_eq!(d["capabilities"], 1_734_653);
    assert_eq!(d["compress"], false);
    assert_eq!(d["presence"]["status"], "unknown");
    assert_eq!(d["client_state"]["guild_versions"], json!({}));
    assert_eq!(d["properties"]["browser"], "Chrome");
    assert_eq!(d["properties"]["release_channel"], "stable");
    assert!(d["properties"]["client_build_number"].as_u64().unwrap() > 400_000);
    assert!(
        d["properties"]["browser_user_agent"]
            .as_str()
            .unwrap()
            .contains("Chrome/")
    );
}

#[test]
fn super_properties_is_base64_json_of_the_properties() {
    use base64::Engine;
    let props = ClientProperties::default();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(props.super_properties())
        .unwrap();
    let json: Value = serde_json::from_slice(&decoded).unwrap();
    assert_eq!(json["client_build_number"], props.client_build_number);
    assert_eq!(json["client_event_source"], Value::Null);
}

#[test]
fn guild_subscription_frame() {
    use rustcord_proto::gateway::GuildSubscription;
    let frame = Outgoing::GuildSubscriptions(vec![(
        Id(10),
        GuildSubscription {
            typing: true,
            activities: true,
            threads: true,
            channels: vec![(Id(20), vec![(0, 99)])],
        },
    )]);
    let json: Value = serde_json::from_str(&frame.to_json()).unwrap();
    assert_eq!(
        json,
        json!({"op": 37, "d": {"subscriptions": {"10": {
            "typing": true, "activities": true, "threads": true,
            "channels": {"20": [[0, 99]]}
        }}}})
    );
}

#[test]
fn voice_state_frame_leaves_with_null_channel() {
    let frame = Outgoing::UpdateVoiceState {
        guild_id: Some(Id(1)),
        channel_id: None,
        self_mute: false,
        self_deaf: false,
        self_video: false,
    };
    let json: Value = serde_json::from_str(&frame.to_json()).unwrap();
    assert_eq!(json["op"], 4);
    assert_eq!(json["d"]["guild_id"], "1");
    assert_eq!(json["d"]["channel_id"], Value::Null);
}

#[test]
fn heartbeat_serializes_null_seq() {
    assert_eq!(Outgoing::Heartbeat(None).to_json(), r#"{"op":1,"d":null}"#);
    assert_eq!(
        Outgoing::Heartbeat(Some(42)).to_json(),
        r#"{"op":1,"d":42}"#
    );
}

#[test]
fn resume_serializes_expected_shape() {
    let out = Outgoing::Resume {
        token: "secret-token".into(),
        session_id: "sess".into(),
        seq: 7,
    };
    let json: Value = serde_json::from_str(&out.to_json()).unwrap();
    assert_eq!(
        json,
        json!({"op": 6, "d": {"token": "secret-token", "session_id": "sess", "seq": 7}})
    );
}

#[test]
fn token_never_in_debug_output() {
    let debug = format!("{:?}", Outgoing::Identify(identify()));
    assert!(!debug.contains("secret-token"), "{debug}");
    let debug = format!(
        "{:?}",
        Outgoing::Resume {
            token: "secret-token".into(),
            session_id: "s".into(),
            seq: 1
        }
    );
    assert!(!debug.contains("secret-token"), "{debug}");
}

#[test]
fn dispatch_message_create() {
    let event = Event::from_dispatch(
        "MESSAGE_CREATE",
        json!({"id": "10", "channel_id": "20", "author": {"id": "1", "username": "ada"}, "content": "hi"}),
    );
    match event {
        Event::MessageCreate(msg) => {
            assert_eq!(msg.id, Id(10));
            assert_eq!(msg.content, "hi");
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn dispatch_message_update_is_partial() {
    let event = Event::from_dispatch(
        "MESSAGE_UPDATE",
        json!({"id": "10", "channel_id": "20", "embeds": [{"type": "link", "url": "https://x.example"}]}),
    );
    match event {
        Event::MessageUpdate(update) => {
            assert_eq!(update.id, Id(10));
            assert_eq!(update.channel_id, Id(20));
            assert!(update.content.is_none());
            assert!(update.edited_timestamp.is_none());
            assert_eq!(update.embeds.as_ref().unwrap().len(), 1);
        }
        other => panic!("unexpected {other:?}"),
    }

    let event = Event::from_dispatch(
        "MESSAGE_UPDATE",
        json!({"id": "10", "channel_id": "20", "content": "edited", "edited_timestamp": "2026-12-05T00:00:00+00:00"}),
    );
    match event {
        Event::MessageUpdate(update) => {
            assert_eq!(update.content.as_deref(), Some("edited"));
            assert!(update.embeds.is_none());
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn dispatch_message_delete_and_ack() {
    assert_eq!(
        Event::from_dispatch(
            "MESSAGE_DELETE",
            json!({"id": "10", "channel_id": "20", "guild_id": "1"})
        ),
        Event::MessageDelete {
            id: Id(10),
            channel_id: Id(20)
        }
    );
    assert_eq!(
        Event::from_dispatch(
            "MESSAGE_ACK",
            json!({"channel_id": "20", "message_id": "10", "version": 5})
        ),
        Event::MessageAck {
            channel_id: Id(20),
            message_id: Id(10),
            mention_count: None,
        }
    );
}

#[test]
fn dispatch_channel_and_guild_events() {
    assert!(matches!(
        Event::from_dispatch(
            "CHANNEL_CREATE",
            json!({"id": "5", "type": 0, "name": "new"})
        ),
        Event::ChannelCreate(_)
    ));
    assert!(matches!(
        Event::from_dispatch(
            "CHANNEL_UPDATE",
            json!({"id": "5", "type": 0, "name": "renamed"})
        ),
        Event::ChannelUpdate(_)
    ));
    assert!(matches!(
        Event::from_dispatch("CHANNEL_DELETE", json!({"id": "5", "type": 0})),
        Event::ChannelDelete(_)
    ));
    assert!(matches!(
        Event::from_dispatch(
            "GUILD_CREATE",
            json!({"id": "100", "name": "g", "channels": []})
        ),
        Event::GuildCreate(_)
    ));
    assert_eq!(
        Event::from_dispatch("GUILD_DELETE", json!({"id": "100", "unavailable": true})),
        Event::GuildDelete {
            id: Id(100),
            unavailable: true
        }
    );
    assert_eq!(
        Event::from_dispatch("RESUMED", json!({"_trace": []})),
        Event::Resumed
    );
}

#[test]
fn dispatch_unknown_event_name() {
    assert_eq!(
        Event::from_dispatch("SOME_FUTURE_EVENT", json!({"anything": true})),
        Event::Unknown {
            name: "SOME_FUTURE_EVENT".into()
        }
    );
}

#[test]
fn dispatch_known_event_bad_body_is_malformed_with_a_reason() {
    for (name, body) in [
        ("MESSAGE_CREATE", json!({"id": "10"})),
        ("READY", json!("nope")),
        ("MESSAGE_DELETE", json!({"id": "1"})),
    ] {
        match Event::from_dispatch(name, body) {
            Event::Malformed { name: got, error } => {
                assert_eq!(got, name);
                assert!(!error.is_empty());
            }
            other => panic!("{name} decoded as {other:?}"),
        }
    }
}

#[test]
fn ready_user_account_fixture() {
    let raw: Value = serde_json::from_str(include_str!("fixtures/ready_user.json")).unwrap();
    let Event::Ready(ready) = Event::from_dispatch("READY", raw) else {
        panic!("not ready")
    };
    assert_eq!(ready.session_id, "sess-abc");
    assert_eq!(
        ready.resume_gateway_url.as_deref(),
        Some("wss://gateway-resume.example")
    );
    assert_eq!(ready.user.username, "ada");
    let guild_ids: Vec<Id> = ready.guilds.iter().map(|g| g.id).collect();
    assert_eq!(
        guild_ids,
        vec![Id(100), Id(200)],
        "malformed guild skipped, others kept"
    );
    assert_eq!(ready.guilds[0].name, "Rustaceans");
    assert_eq!(ready.guilds[0].channels.len(), 2);
    assert_eq!(ready.private_channels.len(), 1);
    assert_eq!(
        ready.read_state.len(),
        2,
        "non-channel read state entries are skipped"
    );
    assert_eq!(ready.read_state[0].channel_id, Id(101));
    assert_eq!(ready.read_state[0].last_message_id, Some(Id(899)));
    assert_eq!(ready.read_state[0].mention_count, 2);
    assert_eq!(
        ready.read_state[1].last_message_id, None,
        "0 means never read"
    );
}

#[test]
fn read_state_both_shapes() {
    let bare = json!({
        "session_id": "s", "user": {"id": "1", "username": "ada"},
        "read_state": [{"id": "101", "last_message_id": "899", "mention_count": 1}]
    });
    let Event::Ready(ready) = Event::from_dispatch("READY", bare) else {
        panic!("not ready")
    };
    assert_eq!(ready.read_state.len(), 1);
    assert!(ready.guilds.is_empty());
    assert!(ready.resume_gateway_url.is_none());

    let missing = json!({"session_id": "s", "user": {"id": "1", "username": "ada"}});
    let Event::Ready(ready) = Event::from_dispatch("READY", missing) else {
        panic!("not ready")
    };
    assert!(ready.read_state.is_empty());
}

#[test]
fn deduplicated_ready_is_rehydrated() {
    let ready = Event::from_dispatch(
        "READY",
        json!({
            "session_id": "s",
            "user": {"id": "1", "username": "me"},
            "users": [
                {"id": "2", "username": "friend", "global_name": "Friend"},
                {"id": "1", "username": "me"}
            ],
            "private_channels": [{"id": "50", "type": 1, "recipient_ids": ["2"]}],
            "relationships": [{"id": "2", "type": 1, "user_id": "2"}],
            "guilds": [{
                "id": "100",
                "properties": {"name": "G", "owner_id": "9"},
                "roles": [{"id": "100", "name": "@everyone", "permissions": "1024"}],
                "channels": [{"id": "101", "type": 0, "name": "general",
                    "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": "1024"}]}]
            }],
            "merged_members": [[{"user_id": "1", "roles": ["7"], "nick": "Nick"}]],
            "read_state": {"entries": [{"id": "101", "last_message_id": "5", "mention_count": 2}], "partial": false, "version": 1},
            "user_guild_settings": {"entries": [{"guild_id": "100", "muted": true,
                "channel_overrides": [{"channel_id": "101", "muted": true}]}], "version": 1},
            "sessions": [{"status": "dnd", "session_id": "x"}]
        }),
    );
    let Event::Ready(ready) = ready else {
        panic!("not ready: {ready:?}")
    };
    assert_eq!(
        ready.private_channels[0].recipients[0].display_name(),
        "Friend"
    );
    assert_eq!(
        ready.relationships[0].user.as_ref().unwrap().username,
        "friend"
    );
    let guild = &ready.guilds[0];
    assert_eq!(guild.owner_id, Some(Id(9)));
    assert_eq!(guild.members[0].nick.as_deref(), Some("Nick"));
    assert_eq!(guild.members[0].user.as_ref().unwrap().username, "me");
    assert_eq!(guild.roles[0].permissions.0, 1024);
    assert_eq!(guild.channels[0].permission_overwrites[0].deny.0, 1024);
    assert_eq!(ready.read_state[0].mention_count, 2);
    assert!(ready.user_guild_settings[0].muted);
    assert!(ready.user_guild_settings[0].channel_overrides[0].muted);
    assert_eq!(ready.status, rustcord_proto::model::Status::Dnd);
}

#[test]
fn ready_supplemental_flattens_per_guild_arrays() {
    let event = Event::from_dispatch(
        "READY_SUPPLEMENTAL",
        json!({
            "guilds": [{"id": "100", "voice_states": [{"user_id": "2", "channel_id": "7", "session_id": "a"}]}],
            "merged_members": [[{"user_id": "2", "roles": []}]],
            "merged_presences": {"friends": [{"user_id": "3", "status": "idle"}],
                "guilds": [[{"user_id": "2", "status": "online"}]]}
        }),
    );
    let Event::ReadySupplemental(sup) = event else {
        panic!()
    };
    assert_eq!(sup.voice_states[0].guild_id, Some(Id(100)));
    assert_eq!(sup.members[0].0, Id(100));
    assert_eq!(sup.presences.len(), 2);
    assert_eq!(sup.presences[1].guild_id, Some(Id(100)));
}

#[test]
fn member_list_update_ops() {
    let event = Event::from_dispatch(
        "GUILD_MEMBER_LIST_UPDATE",
        json!({
            "guild_id": "100", "id": "everyone", "member_count": 10, "online_count": 2,
            "groups": [{"id": "online", "count": 2}, {"id": "offline", "count": 8}],
            "ops": [
                {"op": "SYNC", "range": [0, 99], "items": [
                    {"group": {"id": "online", "count": 2}},
                    {"member": {"user": {"id": "2", "username": "a"}, "roles": [],
                        "presence": {"user": {"id": "2"}, "status": "online", "activities": [{"name": "Chess", "type": 0}]}}}
                ]},
                {"op": "DELETE", "index": 1},
                {"op": "INSERT", "index": 1, "item": {"member": {"user": {"id": "3", "username": "b"}, "roles": []}}},
                {"op": "WHATEVER"}
            ]
        }),
    );
    let Event::GuildMemberListUpdate(update) = event else {
        panic!()
    };
    use rustcord_proto::gateway::{MemberListItem, MemberListOp};
    assert_eq!(update.list_id, "everyone");
    assert_eq!(update.ops.len(), 3);
    let MemberListOp::Sync { start: 0, items } = &update.ops[0] else {
        panic!()
    };
    let MemberListItem::Member { presence, .. } = &items[1] else {
        panic!()
    };
    assert_eq!(
        presence.as_ref().unwrap().activities[0].summary(),
        "Playing Chess"
    );
    assert_eq!(update.ops[1], MemberListOp::Delete { index: 1 });
}

#[test]
fn passive_update_and_reactions_and_typing() {
    let Event::PassiveUpdate(update) = Event::from_dispatch(
        "PASSIVE_UPDATE_V2",
        json!({"guild_id": "1", "updated_channels": [{"id": "2", "last_message_id": "9"}],
            "updated_voice_states": [], "removed_voice_states": ["4"], "updated_members": []}),
    ) else {
        panic!()
    };
    assert_eq!(update.channels[0].last_message_id, Some(Id(9)));
    assert_eq!(update.removed_voice_states, vec![Id(4)]);

    let Event::ReactionAdd(reaction) = Event::from_dispatch(
        "MESSAGE_REACTION_ADD",
        json!({"user_id": "1", "channel_id": "2", "message_id": "3", "emoji": {"id": null, "name": "👍"}}),
    ) else {
        panic!()
    };
    assert_eq!(reaction.emoji.name.as_deref(), Some("👍"));

    assert!(matches!(
        Event::from_dispatch(
            "TYPING_START",
            json!({"channel_id": "2", "user_id": "1", "timestamp": 1})
        ),
        Event::TypingStart {
            channel_id: Id(2),
            user_id: Id(1),
            member: None
        }
    ));
    assert!(matches!(
        Event::from_dispatch(
            "SESSIONS_REPLACE",
            json!([{"session_id": "all", "status": "idle"}])
        ),
        Event::SessionsReplace(rustcord_proto::model::Status::Idle)
    ));
}

#[test]
fn voice_server_debug_hides_token() {
    let event = Event::from_dispatch(
        "VOICE_SERVER_UPDATE",
        json!({"guild_id": "1", "token": "voice-secret", "endpoint": "x.discord.media:443"}),
    );
    assert!(!format!("{event:?}").contains("voice-secret"));
}

#[test]
fn stream_frames_and_events() {
    let frame = |outgoing: Outgoing| -> serde_json::Value {
        serde_json::from_str(&outgoing.to_json()).unwrap()
    };
    assert_eq!(
        frame(Outgoing::StreamCreate {
            guild_id: Some(Id(1)),
            channel_id: Id(2)
        }),
        serde_json::json!({"op": 18, "d": {"type": "guild", "guild_id": "1", "channel_id": "2", "preferred_region": null}})
    );
    assert_eq!(
        frame(Outgoing::StreamCreate {
            guild_id: None,
            channel_id: Id(2)
        }),
        serde_json::json!({"op": 18, "d": {"type": "call", "channel_id": "2", "preferred_region": null}})
    );
    assert_eq!(
        frame(Outgoing::StreamWatch {
            stream_key: "guild:1:2:3".into()
        }),
        serde_json::json!({"op": 20, "d": {"stream_key": "guild:1:2:3"}})
    );
    assert_eq!(
        frame(Outgoing::StreamDelete {
            stream_key: "call:2:3".into()
        }),
        serde_json::json!({"op": 19, "d": {"stream_key": "call:2:3"}})
    );

    let key = StreamKey::parse("guild:1:2:3").unwrap();
    assert_eq!(
        (key.guild_id, key.channel_id, key.user_id),
        (Some(Id(1)), Id(2), Id(3))
    );
    assert_eq!(key.to_string(), "guild:1:2:3");
    let key = StreamKey::parse("call:2:3").unwrap();
    assert_eq!((key.guild_id, key.to_string().as_str()), (None, "call:2:3"));
    for bad in ["", "guild:1:2", "call:2:3:4", "lobby:1:2", "guild:a:2:3"] {
        assert_eq!(StreamKey::parse(bad), None, "{bad}");
    }

    let created = Event::from_dispatch(
        "STREAM_CREATE",
        serde_json::json!({"stream_key": "guild:1:2:3", "rtc_server_id": "99", "region": "x", "viewer_ids": [], "paused": false}),
    );
    assert_eq!(
        created,
        Event::StreamCreate {
            stream_key: "guild:1:2:3".into(),
            rtc_server_id: Id(99),
            paused: false
        }
    );
    let server = Event::from_dispatch(
        "STREAM_SERVER_UPDATE",
        serde_json::json!({"stream_key": "guild:1:2:3", "endpoint": "x.discord.media:443", "token": "stream-secret"}),
    );
    assert!(!format!("{server:?}").contains("stream-secret"));
    assert!(
        matches!(server, Event::StreamServerUpdate(server) if server.endpoint.as_deref() == Some("x.discord.media:443"))
    );
    assert_eq!(
        Event::from_dispatch(
            "STREAM_DELETE",
            serde_json::json!({"stream_key": "guild:1:2:3", "reason": "stream_ended"})
        ),
        Event::StreamDelete {
            stream_key: "guild:1:2:3".into(),
            reason: "stream_ended".into()
        }
    );
}

#[test]
fn presence_carries_the_song_after_the_custom_status() {
    let frame = Outgoing::UpdatePresence {
        status: rustcord_proto::model::Status::Online,
        afk: false,
        custom: Some(("coding".into(), None)),
        listening: Some(Listening {
            name: "Apple Music".into(),
            title: "Song".into(),
            artist: Some("Artist".into()),
            start_ms: Some(1_000),
            end_ms: Some(201_000),
        }),
    };
    let json: Value = serde_json::from_str(&frame.to_json()).unwrap();
    assert_eq!(json["op"], 3);
    let activities = json["d"]["activities"].as_array().unwrap();
    assert_eq!(activities.len(), 2);
    assert_eq!(activities[0]["type"], 4);
    assert_eq!(
        activities[1],
        json!({"name": "Apple Music", "type": 2, "details": "Song", "state": "Artist",
            "timestamps": {"start": 1000, "end": 201000}})
    );
}

#[test]
fn spotify_activity_gives_cover_and_progress() {
    let activity: rustcord_proto::model::Activity = serde_json::from_value(json!({
        "id": "spotify:1", "name": "Spotify", "type": 2, "flags": 48,
        "details": "Blinding Lights", "state": "The Weeknd", "sync_id": "0VjIjW4GlUZAMYd2vXMi3b",
        "timestamps": {"start": 1_000, "end": "201000"},
        "assets": {"large_image": "spotify:ab67616d0000b273", "large_text": "After Hours"}
    }))
    .unwrap();
    assert!(activity.is_spotify());
    assert_eq!(
        activity
            .large_image_url("https://cdn.discordapp.com")
            .as_deref(),
        Some("https://i.scdn.co/image/ab67616d0000b273")
    );
    assert_eq!(activity.progress(64_000), Some((63_000, 200_000)));
    assert_eq!(activity.progress(999_999), Some((200_000, 200_000)));
    assert_eq!(
        activity.assets.unwrap().large_text.as_deref(),
        Some("After Hours")
    );
}
