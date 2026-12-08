use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rustcord_proto::client::ClientProperties;
use rustcord_proto::gateway::conn::{
    Backoff, ConnStatus, GatewayConfig, GatewayUpdate, backoff_delay, connect,
};
use rustcord_proto::gateway::{Event, FatalReason, Identify};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::Receiver;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{WebSocketStream, accept_async};

const STEP: Duration = Duration::from_secs(5);

type Socket = WebSocketStream<TcpStream>;

fn config(url: &str) -> GatewayConfig {
    GatewayConfig {
        url: url.to_owned(),
        identify: Identify::new("tok", ClientProperties::default()),
        backoff: Backoff {
            initial: Duration::from_millis(10),
            max: Duration::from_millis(40),
            stable_after: Duration::ZERO,
            fresh_spacing: Duration::ZERO,
            invalid_wait: Duration::ZERO,
        },
        handshake_timeout: Duration::from_millis(300),
    }
}

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    (listener, url)
}

async fn accept(listener: &TcpListener) -> Socket {
    let (stream, _) = timeout(STEP, listener.accept())
        .await
        .expect("client connects")
        .unwrap();
    accept_async(stream).await.unwrap()
}

async fn send(socket: &mut Socket, value: Value) {
    socket.send(Message::text(value.to_string())).await.unwrap();
}

/// Reads the next frame with the given opcode, skipping others.
async fn recv_op(socket: &mut Socket, op: u64) -> Value {
    loop {
        let message = timeout(STEP, socket.next())
            .await
            .expect("client sends a frame")
            .unwrap()
            .unwrap();
        if let Message::Text(text) = message {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["op"] == op {
                return value;
            }
        }
    }
}

async fn hello(socket: &mut Socket, interval_ms: u64) {
    send(
        socket,
        json!({"op": 10, "d": {"heartbeat_interval": interval_ms}}),
    )
    .await;
}

async fn ready(socket: &mut Socket, resume_url: &str) {
    send(
        socket,
        json!({"op": 0, "s": 1, "t": "READY", "d": {
            "session_id": "sess", "resume_gateway_url": resume_url,
            "user": {"id": "1", "username": "ada"}
        }}),
    )
    .await;
}

async fn next_update(rx: &mut Receiver<GatewayUpdate>) -> GatewayUpdate {
    timeout(STEP, rx.recv())
        .await
        .expect("an update arrives")
        .expect("the driver is running")
}

/// Waits for a status, skipping events.
async fn expect_status(rx: &mut Receiver<GatewayUpdate>, wanted: ConnStatus) {
    loop {
        if let GatewayUpdate::Status(status) = next_update(rx).await {
            assert_eq!(status, wanted);
            return;
        }
    }
}

#[test]
fn backoff_grows_and_caps() {
    let backoff = Backoff {
        initial: Duration::from_secs(1),
        max: Duration::from_secs(60),
        ..Backoff::default()
    };
    let delays: Vec<u64> = (1..=9)
        .map(|n| backoff_delay(&backoff, n).as_secs())
        .collect();
    assert_eq!(delays, vec![1, 2, 4, 8, 16, 32, 60, 60, 60]);
    assert_eq!(backoff_delay(&backoff, 0), Duration::ZERO);
    assert_eq!(backoff_delay(&backoff, u32::MAX).as_secs(), 60);
}

#[tokio::test]
async fn connects_and_identifies() {
    let (listener, url) = listen().await;
    let (mut rx, _handle) = connect(config(&url));
    assert_eq!(
        next_update(&mut rx).await,
        GatewayUpdate::Status(ConnStatus::Connecting)
    );

    let mut socket = accept(&listener).await;
    hello(&mut socket, 60_000).await;
    let identify = recv_op(&mut socket, 2).await;
    assert_eq!(identify["d"]["token"], "tok");
    ready(&mut socket, &url).await;

    assert_eq!(
        next_update(&mut rx).await,
        GatewayUpdate::Status(ConnStatus::Connected)
    );
    assert!(matches!(
        next_update(&mut rx).await,
        GatewayUpdate::Event(Event::Ready(_))
    ));

    send(
        &mut socket,
        json!({"op": 0, "s": 2, "t": "MESSAGE_CREATE", "d": {
            "id": "10", "channel_id": "20", "author": {"id": "1", "username": "ada"}
        }}),
    )
    .await;
    assert!(matches!(
        next_update(&mut rx).await,
        GatewayUpdate::Event(Event::MessageCreate(_))
    ));
}

#[tokio::test]
async fn requests_json_encoding_and_api_version() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let (_rx, _handle) = connect(config(&url));
    let (stream, _) = timeout(STEP, listener.accept()).await.unwrap().unwrap();
    let mut query = String::new();
    let callback =
        |request: &tokio_tungstenite::tungstenite::handshake::server::Request,
         response: tokio_tungstenite::tungstenite::handshake::server::Response| {
            query = request.uri().query().unwrap_or_default().to_owned();
            Ok(response)
        };
    let _socket = tokio_tungstenite::accept_hdr_async(stream, callback)
        .await
        .unwrap();
    assert_eq!(query, "v=9&encoding=json");
}

#[tokio::test]
async fn sends_heartbeats() {
    let (listener, url) = listen().await;
    let (_rx, _handle) = connect(config(&url));
    let mut socket = accept(&listener).await;
    hello(&mut socket, 50).await;
    recv_op(&mut socket, 2).await;
    let first = recv_op(&mut socket, 1).await;
    assert_eq!(first["d"], Value::Null);
    send(&mut socket, json!({"op": 11})).await;
    recv_op(&mut socket, 1).await;
}

#[tokio::test]
async fn resumes_after_server_drop() {
    let (listener, url) = listen().await;
    let (mut rx, _handle) = connect(config(&url));
    expect_status(&mut rx, ConnStatus::Connecting).await;

    let mut socket = accept(&listener).await;
    hello(&mut socket, 60_000).await;
    recv_op(&mut socket, 2).await;
    ready(&mut socket, &url).await;
    expect_status(&mut rx, ConnStatus::Connected).await;
    drop(socket);

    expect_status(&mut rx, ConnStatus::Reconnecting { attempt: 1 }).await;
    let mut socket = accept(&listener).await;
    hello(&mut socket, 60_000).await;
    let resume = recv_op(&mut socket, 6).await;
    assert_eq!(
        resume["d"],
        json!({"token": "tok", "session_id": "sess", "seq": 1})
    );
    send(
        &mut socket,
        json!({"op": 0, "s": 2, "t": "RESUMED", "d": {}}),
    )
    .await;
    expect_status(&mut rx, ConnStatus::Connected).await;
}

#[tokio::test]
async fn keeps_retrying_while_the_server_is_down() {
    let (listener, url) = listen().await;
    drop(listener);
    let (mut rx, _handle) = connect(config(&url));
    expect_status(&mut rx, ConnStatus::Connecting).await;
    for attempt in 1..=4 {
        expect_status(&mut rx, ConnStatus::Reconnecting { attempt }).await;
    }
}

#[tokio::test]
async fn fatal_close_stops_reconnecting() {
    let (listener, url) = listen().await;
    let (mut rx, _handle) = connect(config(&url));
    expect_status(&mut rx, ConnStatus::Connecting).await;
    let mut socket = accept(&listener).await;
    hello(&mut socket, 60_000).await;
    recv_op(&mut socket, 2).await;
    socket
        .close(Some(CloseFrame {
            code: CloseCode::from(4004),
            reason: "Authentication failed.".into(),
        }))
        .await
        .unwrap();

    expect_status(
        &mut rx,
        ConnStatus::Failed(FatalReason::AuthenticationFailed),
    )
    .await;
    assert!(
        timeout(STEP, rx.recv()).await.unwrap().is_none(),
        "the driver stops"
    );
}

#[tokio::test]
async fn shutdown_closes_the_connection() {
    let (listener, url) = listen().await;
    let (mut rx, handle) = connect(config(&url));
    let mut socket = accept(&listener).await;
    hello(&mut socket, 60_000).await;
    recv_op(&mut socket, 2).await;

    handle.shutdown();
    // The server sees the connection end...
    loop {
        match timeout(STEP, socket.next())
            .await
            .expect("the connection ends")
        {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
            Some(Ok(_)) => {}
        }
    }
    // ...and the update stream finishes.
    while let Some(_update) = timeout(STEP, rx.recv()).await.unwrap() {}
}

#[tokio::test]
async fn dropping_the_receiver_stops_the_driver() {
    let (listener, url) = listen().await;
    let (rx, handle) = connect(config(&url));
    let mut socket = accept(&listener).await;
    hello(&mut socket, 60_000).await;
    recv_op(&mut socket, 2).await;
    drop(rx);
    ready(&mut socket, &url).await;
    timeout(STEP, handle.finished())
        .await
        .expect("the driver stops when nobody listens");
}

#[tokio::test]
async fn a_server_that_never_greets_is_given_up_on_and_tried_again() {
    let (listener, url) = listen().await;
    let (_updates, _handle) = connect(config(&url));
    // The first connection is accepted and then nothing is said.
    let _silent = accept(&listener).await;
    // The client must not wait on it forever.
    let _second = accept(&listener).await;
}

#[tokio::test]
async fn a_session_dropped_at_once_keeps_the_waits_growing() {
    let (listener, url) = listen().await;
    let mut config = config(&url);
    config.backoff.stable_after = Duration::from_secs(60);
    let (mut rx, _handle) = connect(config);
    expect_status(&mut rx, ConnStatus::Connecting).await;

    for attempt in 1..=3 {
        let mut socket = accept(&listener).await;
        hello(&mut socket, 60_000).await;
        // The first connection logs in; the later ones resume.
        recv_op(&mut socket, if attempt == 1 { 2 } else { 6 }).await;
        if attempt == 1 {
            ready(&mut socket, &url).await;
        } else {
            let resumed = json!({"op": 0, "s": attempt, "t": "RESUMED", "d": {}});
            send(&mut socket, resumed).await;
        }
        expect_status(&mut rx, ConnStatus::Connected).await;
        drop(socket);
        expect_status(&mut rx, ConnStatus::Reconnecting { attempt }).await;
    }
}

#[tokio::test]
async fn fresh_logins_are_spaced_out() {
    let (listener, url) = listen().await;
    let mut config = config(&url);
    config.backoff.fresh_spacing = Duration::from_millis(600);
    let (mut rx, _handle) = connect(config);
    expect_status(&mut rx, ConnStatus::Connecting).await;

    let mut socket = accept(&listener).await;
    let first = std::time::Instant::now();
    hello(&mut socket, 60_000).await;
    recv_op(&mut socket, 2).await;
    // The session is refused and cannot be resumed.
    send(&mut socket, json!({"op": 9, "d": false})).await;

    let mut socket = accept(&listener).await;
    hello(&mut socket, 60_000).await;
    recv_op(&mut socket, 2).await;
    assert!(
        first.elapsed() >= Duration::from_millis(550),
        "logged in again after only {:?}",
        first.elapsed()
    );
}
