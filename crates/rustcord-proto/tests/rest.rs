use std::time::{Duration, Instant};

use rustcord_proto::Id;
use rustcord_proto::rest::{Client, CreateMessage, RestError};
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "secret-token";

fn message(id: u64) -> serde_json::Value {
    json!({
        "id": id.to_string(), "channel_id": "20",
        "author": {"id": "1", "username": "ada"}, "content": format!("m{id}")
    })
}

async fn setup() -> (MockServer, Client) {
    let server = MockServer::start().await;
    let client = Client::new(TOKEN, &server.uri()).unwrap();
    (server, client)
}

#[tokio::test]
async fn sends_authorization_header() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/channels/20/messages"))
        .and(header("authorization", TOKEN))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    assert!(
        client
            .get_messages(Id(20), None, 50)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn get_messages_before_cursor() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/channels/20/messages"))
        .and(query_param("limit", "50"))
        .and(query_param("before", "900"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([message(899), {"id": "broken"}, message(898)])),
        )
        .expect(1)
        .mount(&server)
        .await;
    let page = client
        .get_messages(Id(20), Some(Id(900)), 50)
        .await
        .unwrap();
    let ids: Vec<u64> = page.iter().map(|m| m.id.0).collect();
    assert_eq!(
        ids,
        vec![899, 898],
        "a malformed message is skipped, not fatal"
    );
}

#[tokio::test]
async fn get_messages_without_cursor_omits_before_and_clamps_limit() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/channels/20/messages"))
        .and(query_param("limit", "100"))
        .and(query_param_is_missing("before"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    client.get_messages(Id(20), None, 250).await.unwrap();
}

#[tokio::test]
async fn send_message_with_reply() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/channels/20/messages"))
        .and(body_json(json!({
            "content": "hi", "nonce": "n1", "message_reference": {"message_id": "10"}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(message(11)))
        .expect(1)
        .mount(&server)
        .await;
    let sent = client
        .send_message(
            Id(20),
            &CreateMessage {
                content: "hi".into(),
                nonce: Some("n1".into()),
                reply_to: Some(Id(10)),
                attachments: Vec::new(),
                stickers: Vec::new(),
                silent_reply: false,
                forward: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(sent.id, Id(11));
}

#[tokio::test]
async fn send_message_plain_omits_optional_keys() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/channels/20/messages"))
        .and(body_json(json!({"content": "hi"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(message(11)))
        .expect(1)
        .mount(&server)
        .await;
    client
        .send_message(
            Id(20),
            &CreateMessage {
                content: "hi".into(),
                nonce: None,
                reply_to: None,
                attachments: Vec::new(),
                stickers: Vec::new(),
                silent_reply: false,
                forward: None,
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn edit_delete_and_ack() {
    let (server, client) = setup().await;
    Mock::given(method("PATCH"))
        .and(path("/channels/20/messages/11"))
        .and(body_json(json!({"content": "edited"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(message(11)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/channels/20/messages/11"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/channels/20/messages/11/ack"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"token": null})))
        .expect(1)
        .mount(&server)
        .await;
    client.edit_message(Id(20), Id(11), "edited").await.unwrap();
    client.delete_message(Id(20), Id(11)).await.unwrap();
    client.ack_message(Id(20), Id(11)).await.unwrap();
}

#[tokio::test]
async fn retries_after_429() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/channels/20/messages"))
        .respond_with(
            ResponseTemplate::new(429).set_body_json(
                json!({"message": "slow down", "retry_after": 0.2, "global": false}),
            ),
        )
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/channels/20/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(message(11)))
        .expect(1)
        .mount(&server)
        .await;

    let start = Instant::now();
    let sent = client
        .send_message(
            Id(20),
            &CreateMessage {
                content: "hi".into(),
                nonce: None,
                reply_to: None,
                attachments: Vec::new(),
                stickers: Vec::new(),
                silent_reply: false,
                forward: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(sent.id, Id(11));
    assert!(
        start.elapsed() >= Duration::from_millis(200),
        "waited {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn gives_up_after_three_retries() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/channels/20/messages"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({"retry_after": 0.01})))
        .expect(4)
        .mount(&server)
        .await;
    let err = client
        .send_message(
            Id(20),
            &CreateMessage {
                content: "hi".into(),
                nonce: None,
                reply_to: None,
                attachments: Vec::new(),
                stickers: Vec::new(),
                silent_reply: false,
                forward: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, RestError::RateLimited { .. }), "{err:?}");
}

#[tokio::test]
async fn very_long_rate_limit_fails_fast() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/channels/20/messages"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({"retry_after": 3600.0})))
        .expect(1)
        .mount(&server)
        .await;
    let start = Instant::now();
    let err = client.get_messages(Id(20), None, 50).await.unwrap_err();
    assert!(
        matches!(err, RestError::RateLimited { retry_after } if retry_after >= Duration::from_secs(3600))
    );
    assert!(start.elapsed() < Duration::from_secs(5));

    // The route stays blocked, and later calls are told so instead of hanging.
    let again = tokio::time::timeout(
        Duration::from_secs(2),
        client.get_messages(Id(20), None, 50),
    )
    .await
    .expect("a blocked route must fail fast");
    assert!(matches!(again, Err(RestError::RateLimited { .. })));
}

#[tokio::test]
async fn exhausted_bucket_delays_the_next_request_on_that_route_only() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/channels/20/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-ratelimit-remaining", "0")
                .insert_header("x-ratelimit-reset-after", "0.3")
                .set_body_json(json!([])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/channels/21/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    client.get_messages(Id(20), None, 50).await.unwrap();

    let start = Instant::now();
    client.get_messages(Id(21), None, 50).await.unwrap();
    assert!(
        start.elapsed() < Duration::from_millis(250),
        "other route waited {:?}",
        start.elapsed()
    );

    let start = Instant::now();
    client.get_messages(Id(20), None, 50).await.unwrap();
    assert!(
        start.elapsed() >= Duration::from_millis(250),
        "same route waited {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn global_rate_limit_pauses_every_route() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/channels/20/messages"))
        .respond_with(
            ResponseTemplate::new(429).set_body_json(json!({"retry_after": 0.3, "global": true})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let first = client.get_messages(Id(20), None, 50);
    let second = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let start = Instant::now();
        client.get_messages(Id(21), None, 50).await.unwrap();
        start.elapsed()
    };
    let (first, second_waited) = tokio::join!(first, second);
    first.unwrap();
    assert!(
        second_waited >= Duration::from_millis(150),
        "waited only {second_waited:?}"
    );
}

#[tokio::test]
async fn error_statuses_map_to_errors() {
    let (server, client) = setup().await;
    for (channel, status) in [(401u64, 401u16), (403, 403), (404, 404), (500, 500)] {
        Mock::given(method("GET"))
            .and(path(format!("/channels/{channel}/messages")))
            .respond_with(
                ResponseTemplate::new(status).set_body_json(json!({"message": "x", "code": 0})),
            )
            .mount(&server)
            .await;
    }
    assert!(matches!(
        client.get_messages(Id(403), None, 50).await,
        Err(RestError::Forbidden)
    ));
    assert!(matches!(
        client.get_messages(Id(404), None, 50).await,
        Err(RestError::NotFound)
    ));
    assert!(matches!(
        client.get_messages(Id(500), None, 50).await,
        Err(RestError::Http(500))
    ));
    assert!(matches!(
        client.get_messages(Id(401), None, 50).await,
        Err(RestError::Unauthorized)
    ));
}

#[tokio::test]
async fn nothing_is_sent_after_the_token_was_refused() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({"message": "401: Unauthorized", "code": 0})),
        )
        .expect(1)
        .mount(&server)
        .await;
    for channel in [20, 21, 22] {
        assert!(matches!(
            client.get_messages(Id(channel), None, 50).await,
            Err(RestError::Unauthorized)
        ));
    }
}

#[tokio::test]
async fn a_429_without_a_wait_stops_everything_and_is_not_retried() {
    let (server, client) = setup().await;
    // What Discord's edge answers when it turns an address away.
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(429).set_body_string("error code: 1015"))
        .expect(1)
        .mount(&server)
        .await;
    let start = Instant::now();
    assert!(matches!(
        client.get_messages(Id(20), None, 50).await,
        Err(RestError::RateLimited { .. })
    ));
    assert!(matches!(
        client.get_messages(Id(21), None, 50).await,
        Err(RestError::RateLimited { .. })
    ));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn the_retry_after_header_is_honored_without_a_body() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/channels/20/messages"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let start = Instant::now();
    client.get_messages(Id(20), None, 50).await.unwrap();
    assert!(
        start.elapsed() >= Duration::from_secs(1),
        "waited {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn a_burst_of_requests_is_spread_out() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(20)
        .mount(&server)
        .await;
    let start = Instant::now();
    let calls = (0..20).map(|n| client.get_messages(Id(100 + n), None, 50));
    for result in futures_util::future::join_all(calls).await {
        result.unwrap();
    }
    // Eight a second: twenty take two more seconds than the first eight.
    assert!(
        start.elapsed() >= Duration::from_millis(1900),
        "took only {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn many_refusals_stop_the_client_before_the_edge_does() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(403).set_body_json(json!({"message": "x", "code": 50013})),
        )
        .expect(100)
        .mount(&server)
        .await;
    for n in 0..100 {
        assert!(matches!(
            client.get_messages(Id(1000 + n), None, 50).await,
            Err(RestError::Forbidden)
        ));
    }
    assert!(matches!(
        client.get_messages(Id(5), None, 50).await,
        Err(RestError::RateLimited { .. })
    ));
}

#[tokio::test]
async fn marks_many_channels_read_in_one_request() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/read-states/ack-bulk"))
        .and(body_json(json!({"read_states": [
            {"channel_id": "20", "message_id": "11", "read_state_type": 0},
            {"channel_id": "21", "message_id": "12", "read_state_type": 0},
        ]})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    client
        .ack_bulk(&[(Id(20), Id(11)), (Id(21), Id(12))])
        .await
        .unwrap();
}

#[tokio::test]
async fn captcha_response_maps_to_error() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/channels/20/messages"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "captcha_key": ["captcha-required"], "captcha_sitekey": "x", "captcha_service": "hcaptcha"
        })))
        .expect(1)
        .mount(&server)
        .await;
    let err = client
        .send_message(
            Id(20),
            &CreateMessage {
                content: "hi".into(),
                nonce: None,
                reply_to: None,
                attachments: Vec::new(),
                stickers: Vec::new(),
                silent_reply: false,
                forward: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, RestError::CaptchaRequired), "{err:?}");
}

#[tokio::test]
async fn network_failure_is_an_error() {
    let client = Client::new(TOKEN, "http://127.0.0.1:1").unwrap();
    assert!(matches!(
        client.get_messages(Id(20), None, 50).await,
        Err(RestError::Network(_))
    ));
}

#[tokio::test]
async fn token_never_in_debug_or_error_output() {
    let client = Client::new(TOKEN, "http://127.0.0.1:1").unwrap();
    assert!(!format!("{client:?}").contains(TOKEN));
    let err = client.get_messages(Id(20), None, 50).await.unwrap_err();
    assert!(!format!("{err:?} {err}").contains(TOKEN));
}

#[test]
fn rejects_token_that_cannot_be_a_header() {
    assert!(matches!(
        Client::new("bad\ntoken", "http://x.example"),
        Err(RestError::InvalidToken)
    ));
}

#[tokio::test]
async fn server_management_requests() {
    let (server, client) = setup().await;
    let expect = |verb: &'static str,
                  at: &'static str,
                  body: Option<serde_json::Value>,
                  reply: serde_json::Value| {
        let mock = Mock::given(method(verb)).and(path(at));
        let mock = match body {
            Some(body) => mock.and(body_json(body)),
            None => mock,
        };
        mock.respond_with(ResponseTemplate::new(200).set_body_json(reply))
            .expect(1)
    };
    expect(
        "PATCH",
        "/channels/20",
        Some(json!({"name": "help", "rate_limit_per_user": 10})),
        json!({}),
    )
    .mount(&server)
    .await;
    expect(
        "POST",
        "/guilds/5/channels",
        Some(json!({"name": "new", "type": 0})),
        json!({}),
    )
    .mount(&server)
    .await;
    expect("DELETE", "/channels/21", None, json!({}))
        .mount(&server)
        .await;
    expect(
        "POST",
        "/channels/20/invites",
        Some(json!({"max_age": 3600, "max_uses": 0, "temporary": false})),
        json!({"code": "abc123"}),
    )
    .mount(&server)
    .await;
    expect(
        "PATCH",
        "/guilds/5",
        Some(json!({"name": "Renamed"})),
        json!({}),
    )
    .mount(&server)
    .await;
    expect(
        "PATCH",
        "/guilds/5/members/7",
        Some(json!({"communication_disabled_until": null})),
        json!({}),
    )
    .mount(&server)
    .await;
    expect("PUT", "/guilds/5/members/7/roles/9", None, json!({}))
        .mount(&server)
        .await;
    expect("DELETE", "/guilds/5/members/7/roles/9", None, json!({}))
        .mount(&server)
        .await;
    expect("DELETE", "/guilds/5/members/7", None, json!({}))
        .mount(&server)
        .await;
    expect(
        "PUT",
        "/guilds/5/bans/7",
        Some(json!({"delete_message_seconds": 0})),
        json!({}),
    )
    .mount(&server)
    .await;

    expect(
        "POST",
        "/guilds/5/roles",
        Some(json!({"name": "new role"})),
        json!({}),
    )
    .mount(&server)
    .await;
    expect(
        "PATCH",
        "/guilds/5/roles/9",
        Some(json!({"color": 255})),
        json!({}),
    )
    .mount(&server)
    .await;
    expect("DELETE", "/guilds/5/roles/9", None, json!({}))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/guilds"))
        .and(wiremock::matchers::body_partial_json(
            json!({"name": "My place", "channels": []}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": "5"})))
        .expect(1)
        .mount(&server)
        .await;
    client.create_guild("My place").await.unwrap();

    let (guild, user, role) = (Id(5), Id(7), Id(9));
    client.create_role(guild).await.unwrap();
    client
        .edit_role(guild, role, &json!({"color": 255}))
        .await
        .unwrap();
    client.delete_role(guild, role).await.unwrap();
    client
        .edit_channel(Id(20), &json!({"name": "help", "rate_limit_per_user": 10}))
        .await
        .unwrap();
    client
        .create_channel(guild, &json!({"name": "new", "type": 0}))
        .await
        .unwrap();
    client.delete_channel(Id(21)).await.unwrap();
    assert_eq!(client.create_invite(Id(20), 3600).await.unwrap(), "abc123");
    client
        .edit_guild(guild, &json!({"name": "Renamed"}))
        .await
        .unwrap();
    client
        .edit_member(guild, user, &json!({"communication_disabled_until": null}))
        .await
        .unwrap();
    client.set_role(guild, user, role, true).await.unwrap();
    client.set_role(guild, user, role, false).await.unwrap();
    client.kick(guild, user).await.unwrap();
    client.ban(guild, user, 0).await.unwrap();
}

#[tokio::test]
async fn bans_audit_log_and_channel_permissions() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/guilds/5/bans"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"user": {"id": "7", "username": "spammer"}, "reason": "ads"},
            {"user": {"id": "8", "username": "quiet"}, "reason": null},
            {"broken": true}
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/guilds/5/audit-logs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "users": [{"id": "1", "username": "mod"}, {"id": "7", "username": "spammer"}],
            "audit_log_entries": [
                {"id": "900", "user_id": "1", "target_id": "7", "action_type": 22, "reason": "ads"},
                {"id": "899", "user_id": "1", "target_id": "20", "action_type": 11},
                {"id": "898", "user_id": null, "target_id": null, "action_type": 1}
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/channels/20/permissions/9"))
        .and(body_json(
            json!({"type": 0, "allow": "1024", "deny": "2048"}),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/channels/20/permissions/9"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/guilds/5/bans/7"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let bans = client.get_bans(Id(5)).await.unwrap();
    assert_eq!(bans.len(), 2);
    assert_eq!(bans[0].user.username, "spammer");
    assert_eq!(bans[0].reason.as_deref(), Some("ads"));
    assert_eq!(bans[1].reason, None);

    let log = client.get_audit_log(Id(5)).await.unwrap();
    assert_eq!(log.len(), 3);
    assert_eq!((log[0].id, log[0].action), (Id(900), 22));
    assert_eq!(log[0].user.as_ref().unwrap().username, "mod");
    assert_eq!(log[0].target_user.as_ref().unwrap().username, "spammer");
    assert_eq!(log[1].target_id, Some(Id(20)));
    assert_eq!(log[1].target_user, None);
    assert_eq!(log[2].user, None);

    client
        .set_overwrite(Id(20), Id(9), false, 1024, 2048)
        .await
        .unwrap();
    client.delete_overwrite(Id(20), Id(9)).await.unwrap();
    client.unban(Id(5), Id(7)).await.unwrap();
}

#[test]
fn guild_stickers_are_read() {
    let guild: rustcord_proto::model::Guild = serde_json::from_value(json!({
        "id": "100", "properties": {"name": "G"},
        "stickers": [
            {"id": "7101", "name": "Wave", "tags": "wave", "type": 2, "format_type": 1, "guild_id": "100", "available": true},
            {"id": "7104", "name": "Lottie", "tags": "x", "type": 2, "format_type": 3, "available": true}
        ]
    }))
    .unwrap();
    assert_eq!(guild.stickers.len(), 2);
    assert!(guild.stickers[0].is_picture());
    assert!(!guild.stickers[1].is_picture());
}

#[tokio::test]
async fn send_message_with_a_sticker() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/channels/20/messages"))
        .and(body_json(json!({"content": "", "sticker_ids": ["7"]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(message(11)))
        .expect(1)
        .mount(&server)
        .await;
    client
        .send_message(
            Id(20),
            &CreateMessage {
                content: String::new(),
                nonce: None,
                reply_to: None,
                attachments: Vec::new(),
                stickers: vec![Id(7)],
                silent_reply: false,
                forward: None,
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn gif_search_reads_a_bare_list() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/gifs/search"))
        .and(wiremock::matchers::query_param("q", "cat nap"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "a", "title": "A", "url": "https://klipy.com/gifs/a", "src": "https://x/a.webm",
             "gif_src": "https://x/a.webp", "width": 640, "height": 428, "preview": null}
        ])))
        .mount(&server)
        .await;
    let found = client.gifs_search("cat nap", "tr").await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].picture(), "https://x/a.webp");
    assert_eq!(found[0].url, "https://klipy.com/gifs/a");
}

#[tokio::test]
async fn search_sends_filters_as_parameters() {
    use wiremock::matchers::query_param;
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/guilds/5/messages/search"))
        .and(query_param("content", "borrow checker"))
        .and(query_param("author_id", "7"))
        .and(query_param("mentions", "8"))
        .and(query_param("channel_id", "9"))
        .and(query_param("has", "link"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_results": 1, "messages": [[message(11)]]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let filters = rustcord_proto::rest::SearchFilters {
        content: "borrow checker".into(),
        authors: vec![Id(7)],
        mentions: vec![Id(8)],
        channels: vec![Id(9)],
        has: vec!["link".into()],
    };
    let page = client.search(Some(Id(5)), None, &filters, 0).await.unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.messages.len(), 1);
}

#[tokio::test]
async fn profile_reads_badges_and_shared_servers() {
    use wiremock::matchers::query_param;
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/users/7/profile"))
        .and(query_param("type", "popout"))
        .and(query_param("guild_id", "5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "user": {"id": "7", "username": "a", "banner": "a_b1", "accent_color": null},
            "user_profile": {"bio": "hi", "pronouns": "", "banner": null, "accent_color": 255},
            "badges": [{"id": "account_age", "description": "Account Age", "icon": "h1",
                "simple_icon_url": "https://x/y.svg"}],
            "mutual_guilds": [{"id": "5", "nick": null}, {"id": "6", "nick": "n"}]
        })))
        .mount(&server)
        .await;
    let profile = client.get_profile(Id(7), Some(Id(5))).await.unwrap();
    assert_eq!(profile.user, Id(7));
    assert_eq!(profile.bio, "hi");
    assert_eq!(profile.banner.as_deref(), Some("a_b1"));
    assert_eq!(profile.accent, Some(255));
    assert_eq!(profile.badges[0].icon, "h1");
    assert_eq!(profile.mutual_guilds, vec![Id(5), Id(6)]);
}

#[tokio::test]
async fn games_come_back_in_the_order_asked() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/games"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "2", "name": "B", "icon_hash": "i2", "media": {"cover": null, "cover_url": null}},
            {"id": "1", "name": "A", "icon_hash": "i1",
             "media": {"cover": {"type": "url", "value": "https://x/c.jpg"}}}
        ])))
        .mount(&server)
        .await;
    let games = client.games(&[Id(1), Id(2)]).await.unwrap();
    assert_eq!(games[0].name, "A");
    assert_eq!(games[0].cover.as_deref(), Some("https://x/c.jpg"));
    assert_eq!(games[1].cover, None);
    assert_eq!(games[1].icon.as_deref(), Some("i2"));
}
