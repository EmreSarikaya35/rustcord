use rustcord_proto::Id;
use rustcord_proto::gateway::{Event, Identify, IdentifyProperties, Incoming, Opcode, Outgoing};
use serde_json::{Value, json};

fn identify() -> Identify {
    Identify {
        token: "secret-token".into(),
        properties: IdentifyProperties {
            os: "Mac OS X".into(),
            browser: "rustcord".into(),
            device: "".into(),
        },
        capabilities: None,
        compress: false,
    }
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
fn identify_serializes_expected_shape() {
    let json: Value = serde_json::from_str(&Outgoing::Identify(identify()).to_json()).unwrap();
    assert_eq!(
        json,
        json!({
            "op": 2,
            "d": {
                "token": "secret-token",
                "properties": {"os": "Mac OS X", "browser": "rustcord", "device": ""},
                "compress": false
            }
        })
    );

    let mut with_caps = identify();
    with_caps.capabilities = Some(30717);
    let json: Value = serde_json::from_str(&Outgoing::Identify(with_caps).to_json()).unwrap();
    assert_eq!(json["d"]["capabilities"], json!(30717));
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
            message_id: Id(10)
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
fn dispatch_known_event_bad_body_is_unknown() {
    assert_eq!(
        Event::from_dispatch("MESSAGE_CREATE", json!({"id": "10"})),
        Event::Unknown {
            name: "MESSAGE_CREATE".into()
        }
    );
    assert_eq!(
        Event::from_dispatch("READY", json!("nope")),
        Event::Unknown {
            name: "READY".into()
        }
    );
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
