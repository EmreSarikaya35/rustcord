use std::time::{Duration, Instant};

use rustcord_proto::Id;
use rustcord_proto::gateway::{
    Action, Event, FatalReason, Identify, IdentifyProperties, Incoming, Outgoing, Session,
};
use serde_json::json;

const INTERVAL: Duration = Duration::from_millis(40_000);

fn identify() -> Identify {
    Identify {
        token: "tok".into(),
        properties: IdentifyProperties {
            os: "os".into(),
            browser: "b".into(),
            device: "".into(),
        },
        capabilities: None,
        compress: false,
    }
}

fn frame(value: serde_json::Value) -> Incoming {
    Incoming::parse(&value.to_string()).unwrap()
}

fn hello() -> Incoming {
    frame(json!({"op": 10, "d": {"heartbeat_interval": 40_000}}))
}

fn ready(seq: u64) -> Incoming {
    frame(json!({
        "op": 0, "s": seq, "t": "READY",
        "d": {
            "session_id": "sess", "resume_gateway_url": "wss://resume.example",
            "user": {"id": "1", "username": "ada"}
        }
    }))
}

fn message(seq: u64, id: u64) -> Incoming {
    frame(json!({
        "op": 0, "s": seq, "t": "MESSAGE_CREATE",
        "d": {"id": id.to_string(), "channel_id": "20", "author": {"id": "1", "username": "ada"}}
    }))
}

fn ack() -> Incoming {
    frame(json!({"op": 11}))
}

fn sent(actions: &[Action]) -> Vec<&Outgoing> {
    actions
        .iter()
        .filter_map(|a| {
            if let Action::Send(out) = a {
                Some(out)
            } else {
                None
            }
        })
        .collect()
}

fn emitted_message_ids(actions: &[Action]) -> Vec<Id> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Emit(Event::MessageCreate(m)) => Some(m.id),
            _ => None,
        })
        .collect()
}

/// A session that has completed the handshake and received READY with seq 1.
fn ready_session(t0: Instant) -> Session {
    let mut session = Session::new(identify()).with_jitter(0.5);
    session.on_frame(t0, hello());
    session.on_frame(t0, ready(1));
    session
}

#[test]
fn hello_triggers_identify() {
    let t0 = Instant::now();
    let mut session = Session::new(identify()).with_jitter(0.5);
    let actions = session.on_frame(t0, hello());
    assert_eq!(sent(&actions), vec![&Outgoing::Identify(identify())]);
    assert!(
        actions.contains(&Action::WakeAt(t0 + INTERVAL / 2)),
        "{actions:?}"
    );
}

#[test]
fn dispatch_emits_event() {
    let t0 = Instant::now();
    let mut session = Session::new(identify());
    session.on_frame(t0, hello());
    let actions = session.on_frame(t0, ready(1));
    assert!(
        matches!(&actions[..], [Action::Emit(Event::Ready(_))]),
        "{actions:?}"
    );
    let actions = session.on_frame(t0, message(2, 500));
    assert_eq!(emitted_message_ids(&actions), vec![Id(500)]);
}

#[test]
fn heartbeat_schedule() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);

    assert!(
        session
            .on_tick(t0 + INTERVAL / 2 - Duration::from_millis(1))
            .is_empty()
    );

    let first = t0 + INTERVAL / 2;
    let actions = session.on_tick(first);
    assert_eq!(sent(&actions), vec![&Outgoing::Heartbeat(Some(1))]);
    assert!(actions.contains(&Action::WakeAt(first + INTERVAL)));

    session.on_frame(first + Duration::from_millis(50), ack());
    assert!(
        session
            .on_tick(first + INTERVAL - Duration::from_millis(1))
            .is_empty()
    );

    let actions = session.on_tick(first + INTERVAL);
    assert_eq!(sent(&actions), vec![&Outgoing::Heartbeat(Some(1))]);
    assert!(actions.contains(&Action::WakeAt(first + INTERVAL * 2)));
}

#[test]
fn seq_tracked_and_sent_in_heartbeat() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    session.on_frame(t0, message(2, 500));
    session.on_frame(t0, message(3, 501));
    let actions = session.on_tick(t0 + INTERVAL);
    assert_eq!(sent(&actions), vec![&Outgoing::Heartbeat(Some(3))]);
}

#[test]
fn heartbeat_before_any_dispatch_has_null_seq() {
    let t0 = Instant::now();
    let mut session = Session::new(identify()).with_jitter(0.0);
    session.on_frame(t0, hello());
    let actions = session.on_tick(t0);
    assert_eq!(sent(&actions), vec![&Outgoing::Heartbeat(None)]);
}

#[test]
fn missed_ack_reconnects() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    let first = t0 + INTERVAL / 2;
    session.on_tick(first);
    // No ack arrives before the next heartbeat is due.
    let actions = session.on_tick(first + INTERVAL);
    assert_eq!(
        actions,
        vec![Action::Reconnect {
            resume: true,
            url: Some("wss://resume.example".into())
        }]
    );
    // Heartbeats stop until the next Hello.
    assert!(session.on_tick(first + INTERVAL * 3).is_empty());
}

#[test]
fn server_heartbeat_request_answered_immediately() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    let actions = session.on_frame(t0 + Duration::from_secs(1), frame(json!({"op": 1})));
    assert_eq!(actions, vec![Action::Send(Outgoing::Heartbeat(Some(1)))]);
}

#[test]
fn hello_after_ready_triggers_resume() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    session.on_frame(t0, message(2, 500));

    let actions = session.on_closed(Some(1006));
    assert_eq!(
        actions,
        vec![Action::Reconnect {
            resume: true,
            url: Some("wss://resume.example".into())
        }]
    );

    let t1 = t0 + Duration::from_secs(5);
    let actions = session.on_frame(t1, hello());
    assert_eq!(
        sent(&actions),
        vec![&Outgoing::Resume {
            token: "tok".into(),
            session_id: "sess".into(),
            seq: 2
        }]
    );
}

#[test]
fn close_before_ready_reconnects_without_resume() {
    let t0 = Instant::now();
    let mut session = Session::new(identify());
    session.on_frame(t0, hello());
    assert_eq!(
        session.on_closed(None),
        vec![Action::Reconnect {
            resume: false,
            url: None
        }]
    );
    let actions = session.on_frame(t0, hello());
    assert_eq!(sent(&actions), vec![&Outgoing::Identify(identify())]);
}

#[test]
fn replayed_events_after_resume_are_emitted_once_in_order() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    session.on_frame(t0, message(2, 500));
    session.on_frame(t0, message(3, 501));
    session.on_closed(Some(1006));
    session.on_frame(t0, hello());

    let mut ids = Vec::new();
    // The server replays from an older point than the client asked for.
    for (seq, id) in [(3, 501), (4, 502), (5, 503)] {
        ids.extend(emitted_message_ids(&session.on_frame(t0, message(seq, id))));
    }
    assert_eq!(ids, vec![Id(502), Id(503)]);

    let actions = session.on_frame(t0, frame(json!({"op": 0, "s": 6, "t": "RESUMED", "d": {}})));
    assert_eq!(actions, vec![Action::Emit(Event::Resumed)]);
}

#[test]
fn invalid_session_not_resumable_reidentifies() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    session.on_frame(t0, message(2, 500));

    let actions = session.on_frame(t0, frame(json!({"op": 9, "d": false})));
    assert_eq!(
        actions,
        vec![Action::Reconnect {
            resume: false,
            url: None
        }]
    );

    let actions = session.on_frame(t0, hello());
    assert_eq!(sent(&actions), vec![&Outgoing::Identify(identify())]);

    // The new session starts its sequence over; early events must not be
    // mistaken for replays of the old session.
    session.on_frame(t0, ready(1));
    assert_eq!(
        emitted_message_ids(&session.on_frame(t0, message(2, 900))),
        vec![Id(900)]
    );
}

#[test]
fn invalid_session_resumable_resumes() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    let actions = session.on_frame(t0, frame(json!({"op": 9, "d": true})));
    assert_eq!(
        actions,
        vec![Action::Reconnect {
            resume: true,
            url: Some("wss://resume.example".into())
        }]
    );
}

#[test]
fn server_reconnect_request_resumes() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    let actions = session.on_frame(t0, frame(json!({"op": 7, "d": null})));
    assert_eq!(
        actions,
        vec![Action::Reconnect {
            resume: true,
            url: Some("wss://resume.example".into())
        }]
    );
}

#[test]
fn close_4004_is_fatal() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    assert_eq!(
        session.on_closed(Some(4004)),
        vec![Action::Fatal(FatalReason::AuthenticationFailed)]
    );
    for code in [4010, 4011, 4012, 4013, 4014] {
        let mut session = ready_session(t0);
        assert!(
            matches!(session.on_closed(Some(code))[..], [Action::Fatal(_)]),
            "{code}"
        );
    }
}

#[test]
fn close_4007_and_4009_start_a_new_session() {
    let t0 = Instant::now();
    for code in [4007, 4009] {
        let mut session = ready_session(t0);
        assert_eq!(
            session.on_closed(Some(code)),
            vec![Action::Reconnect {
                resume: false,
                url: None
            }],
            "{code}"
        );
        let actions = session.on_frame(t0, hello());
        assert_eq!(sent(&actions), vec![&Outgoing::Identify(identify())]);
    }
}

#[test]
fn unknown_opcode_and_unknown_event_do_not_disturb_the_session() {
    let t0 = Instant::now();
    let mut session = ready_session(t0);
    assert!(
        session
            .on_frame(t0, frame(json!({"op": 77, "d": {}})))
            .is_empty()
    );
    let actions = session.on_frame(t0, frame(json!({"op": 0, "s": 2, "t": "FUTURE", "d": {}})));
    assert_eq!(
        actions,
        vec![Action::Emit(Event::Unknown {
            name: "FUTURE".into()
        })]
    );
    // The unknown event still advanced the sequence.
    let actions = session.on_tick(t0 + INTERVAL);
    assert_eq!(sent(&actions), vec![&Outgoing::Heartbeat(Some(2))]);
}

#[test]
fn hello_without_interval_reconnects() {
    let t0 = Instant::now();
    let mut session = Session::new(identify());
    let actions = session.on_frame(t0, frame(json!({"op": 10, "d": {}})));
    assert_eq!(
        actions,
        vec![Action::Reconnect {
            resume: false,
            url: None
        }]
    );
}
