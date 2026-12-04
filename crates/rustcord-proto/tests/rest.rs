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
        client.get_messages(Id(401), None, 50).await,
        Err(RestError::Unauthorized)
    ));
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
