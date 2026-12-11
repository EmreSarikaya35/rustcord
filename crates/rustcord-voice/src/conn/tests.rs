use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{WebSocketStream, accept_async};

use super::*;
use crate::codec::SAMPLE_RATE;

const KEY: [u8; 32] = [7; 32];
const MODE: &str = "aead_xchacha20_poly1305_rtpsize";
const OWN_SSRC: u32 = 77;
const OWN_VIDEO_SSRC: u32 = 78;
const WAIT: Duration = Duration::from_secs(5);

fn tone() -> Vec<i16> {
    (0..FRAME_LEN / 2)
        .flat_map(|index| {
            let phase = index as f32 * 440.0 * std::f32::consts::TAU / SAMPLE_RATE as f32;
            let sample = (phase.sin() * 0.5 * f32::from(i16::MAX)) as i16;
            [sample, sample]
        })
        .collect()
}

#[test]
fn quiet_frames_send_nothing() {
    let mut outbound = Outbound::new(Encoder::new().unwrap());
    assert!(outbound.on_frame(&[0; FRAME_LEN], false, -45.0).is_empty());
}

#[test]
fn speech_is_announced_sent_and_closed_with_silence() {
    let mut outbound = Outbound::new(Encoder::new().unwrap());
    let loud: [i16; FRAME_LEN] = tone().try_into().unwrap();
    let first = outbound.on_frame(&loud, false, -45.0);
    assert_eq!(first[0], Out::Speaking(true));
    assert!(matches!(&first[1], Out::Packet { timestamp: 960, opus } if opus.len() > 3));
    assert_eq!(outbound.on_frame(&loud, false, -45.0).len(), 1);

    // The microphone goes quiet: the hang time still carries audio.
    for _ in 0..HANG_FRAMES {
        let out = outbound.on_frame(&[0; FRAME_LEN], false, -45.0);
        assert!(matches!(out.as_slice(), [Out::Packet { opus, .. }] if opus.as_slice() != SILENCE));
    }
    // Then five silence frames, the last with the end of speaking.
    for _ in 0..TRAILING_SILENCE - 1 {
        let out = outbound.on_frame(&[0; FRAME_LEN], false, -45.0);
        assert!(matches!(out.as_slice(), [Out::Packet { opus, .. }] if opus.as_slice() == SILENCE));
    }
    let last = outbound.on_frame(&[0; FRAME_LEN], false, -45.0);
    assert!(matches!(
        last.as_slice(),
        [Out::Packet { .. }, Out::Speaking(false)]
    ));
    assert!(outbound.on_frame(&[0; FRAME_LEN], false, -45.0).is_empty());
}

#[test]
fn muting_cuts_speech_off_at_once() {
    let mut outbound = Outbound::new(Encoder::new().unwrap());
    let loud: [i16; FRAME_LEN] = tone().try_into().unwrap();
    outbound.on_frame(&loud, false, -45.0);
    let out = outbound.on_frame(&loud, true, -45.0);
    assert!(matches!(out.as_slice(), [Out::Packet { opus, .. }] if opus.as_slice() == SILENCE));
}

#[test]
fn speech_resuming_during_the_trailing_silence_is_not_announced_twice() {
    let mut outbound = Outbound::new(Encoder::new().unwrap());
    let loud: [i16; FRAME_LEN] = tone().try_into().unwrap();
    outbound.on_frame(&loud, false, -45.0);
    outbound.on_frame(&loud, true, -45.0);
    let out = outbound.on_frame(&loud, false, -45.0);
    assert!(matches!(out.as_slice(), [Out::Packet { opus, .. }] if opus.as_slice() != SILENCE));
}

#[test]
fn a_failed_device_falls_back_on_its_own_side_only() {
    let mut params = VoiceParams {
        endpoint: String::new(),
        server_id: Id(1),
        channel_id: Id(2),
        user_id: Id(3),
        session_id: String::new(),
        token: String::new().into(),
        input_device: Some("Headset".to_owned()),
        output_device: Some("Speakers".to_owned()),
        muted: false,
        deafened: false,
        threshold_db: -45.0,
        output_volume: 1.0,
        input_volume: 1.0,
        listen_only: false,
        want_video: false,
    };
    let mut fallback = Fallback::default();
    assert_eq!(
        fallback.devices(&params),
        (Some("Headset".to_owned()), Some("Speakers".to_owned()))
    );
    fallback.failed(Side::Input);
    assert_eq!(
        fallback.devices(&params),
        (None, Some("Speakers".to_owned()))
    );
    // The choice itself is untouched.
    assert_eq!(params.input_device.as_deref(), Some("Headset"));
    params.output_device = None;
    fallback.failed(Side::Output);
    assert_eq!(fallback.devices(&params), (None, None));
}

#[test]
fn endpoints_become_socket_addresses() {
    assert_eq!(
        socket_url("fra1.discord.media:443"),
        "wss://fra1.discord.media:443/?v=8"
    );
    assert_eq!(socket_url("ws://127.0.0.1:9/"), "ws://127.0.0.1:9/?v=8");
}

/// A stand-in for the voice server: one signaling listener, one media socket.
struct Server {
    listener: TcpListener,
    udp: UdpSocket,
}

impl Server {
    async fn start() -> Self {
        Self {
            listener: TcpListener::bind("127.0.0.1:0").await.unwrap(),
            udp: UdpSocket::bind("127.0.0.1:0").await.unwrap(),
        }
    }

    fn params(&self) -> VoiceParams {
        VoiceParams {
            endpoint: format!("ws://{}", self.listener.local_addr().unwrap()),
            server_id: Id(10),
            channel_id: Id(20),
            user_id: Id(30),
            session_id: "session".to_owned(),
            token: "voice-token".into(),
            input_device: None,
            output_device: None,
            muted: false,
            deafened: false,
            threshold_db: -45.0,
            output_volume: 1.0,
            input_volume: 1.0,
            listen_only: false,
            want_video: false,
        }
    }

    async fn accept(&self) -> WebSocketStream<TcpStream> {
        let (stream, _) = timeout(WAIT, self.listener.accept())
            .await
            .unwrap()
            .unwrap();
        accept_async(stream).await.unwrap()
    }

    /// Walks a fresh client through the handshake. Returns the socket and
    /// the address its media comes from.
    async fn handshake(&self) -> (WebSocketStream<TcpStream>, std::net::SocketAddr) {
        let mut socket = self.accept().await;
        let identify = next_json(&mut socket).await;
        assert_eq!(identify["op"], 0);
        assert_eq!(identify["d"]["server_id"], "10");
        assert_eq!(identify["d"]["user_id"], "30");
        assert_eq!(identify["d"]["session_id"], "session");
        assert_eq!(identify["d"]["token"], "voice-token");
        assert_eq!(identify["d"]["max_dave_protocol_version"], 1);

        send_json(
            &mut socket,
            json!({"op": 8, "d": {"v": 8, "heartbeat_interval": 200.0}}),
        )
        .await;
        let port = self.udp.local_addr().unwrap().port();
        send_json(
            &mut socket,
            json!({"op": 2, "seq": 1, "d": {"ssrc": OWN_SSRC, "ip": "127.0.0.1", "port": port, "modes": [MODE, "unknown"],
                "streams": [{"type": "video", "rid": "100", "ssrc": OWN_VIDEO_SSRC, "rtx_ssrc": OWN_VIDEO_SSRC + 1, "active": false, "quality": 100}]}}),
        )
        .await;

        let mut buffer = [0u8; 128];
        let (len, client) = timeout(WAIT, self.udp.recv_from(&mut buffer))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(len, discovery::PACKET_LEN);
        assert_eq!(&buffer[..8], &[0, 1, 0, 70, 0, 0, 0, 77]);
        let mut response = [0u8; discovery::PACKET_LEN];
        response[..4].copy_from_slice(&[0, 2, 0, 70]);
        response[4..8].copy_from_slice(&OWN_SSRC.to_be_bytes());
        response[8..17].copy_from_slice(b"203.0.113");
        response[72..].copy_from_slice(&4242u16.to_be_bytes());
        self.udp.send_to(&response, client).await.unwrap();

        let select = next_op(&mut socket, 1).await;
        assert_eq!(select["d"]["protocol"], "udp");
        assert_eq!(select["d"]["data"]["address"], "203.0.113");
        assert_eq!(select["d"]["data"]["port"], 4242);
        assert_eq!(select["d"]["data"]["mode"], MODE);
        send_json(
            &mut socket,
            json!({"op": 4, "seq": 2, "d": {"mode": MODE, "secret_key": KEY, "dave_protocol_version": 0}}),
        )
        .await;
        (socket, client)
    }
}

async fn send_json(socket: &mut WebSocketStream<TcpStream>, value: Value) {
    socket
        .send(WsMessage::text(value.to_string()))
        .await
        .unwrap();
}

async fn next_json(socket: &mut WebSocketStream<TcpStream>) -> Value {
    loop {
        match timeout(WAIT, socket.next()).await.unwrap() {
            Some(Ok(WsMessage::Text(text))) => {
                let message: Value = serde_json::from_str(&text).unwrap();
                if message["op"] == 3 {
                    // Like the real server, answer every heartbeat.
                    send_json(socket, json!({"op": 6, "d": {"t": message["d"]["t"]}})).await;
                }
                return message;
            }
            Some(Ok(_)) => {}
            other => panic!("the client went away: {other:?}"),
        }
    }
}

/// The next message with this opcode; others (heartbeats) are skipped.
async fn next_op(socket: &mut WebSocketStream<TcpStream>, op: u64) -> Value {
    loop {
        let message = next_json(socket).await;
        if message["op"] == op {
            return message;
        }
    }
}

/// Waits until the client has surely read what was just sent to it: the
/// first heartbeat may have been on its way already, the second was not.
async fn learned(socket: &mut WebSocketStream<TcpStream>) {
    next_op(socket, 3).await;
    next_op(socket, 3).await;
}

async fn next_event(
    events: &mut UnboundedReceiver<VoiceEvent>,
    wanted: impl Fn(&VoiceEvent) -> bool,
) -> VoiceEvent {
    loop {
        let event = timeout(WAIT, events.recv())
            .await
            .unwrap()
            .expect("the call ended early");
        if wanted(&event) {
            return event;
        }
    }
}

struct Client {
    handle: VoiceHandle,
    events: UnboundedReceiver<VoiceEvent>,
    frames: UnboundedSender<Vec<i16>>,
    mixer: Arc<Mutex<Mixer>>,
}

fn join(params: VoiceParams) -> Client {
    let (events_tx, events) = mpsc::unbounded_channel();
    let (frames, frames_rx) = mpsc::unbounded_channel();
    let mixer = Arc::new(Mutex::new(Mixer::default()));
    let handle = connect_with_audio(params, events_tx, frames_rx, mixer.clone());
    Client {
        handle,
        events,
        frames,
        mixer,
    }
}

#[tokio::test]
async fn a_call_connects_sends_and_receives_audio() {
    let server = Server::start().await;
    let mut client = join(server.params());
    let (mut socket, client_addr) = server.handshake().await;
    next_event(&mut client.events, |event| *event == VoiceEvent::Connected).await;
    assert_eq!(
        next_event(&mut client.events, |event| matches!(
            event,
            VoiceEvent::Encryption { .. }
        ))
        .await,
        VoiceEvent::Encryption {
            active: false,
            code: None
        }
    );

    // The microphone picks something up: speaking is announced and
    // encrypted audio arrives on the media socket.
    for _ in 0..3 {
        client.frames.send(tone()).unwrap();
    }
    let speaking = next_op(&mut socket, 5).await;
    assert_eq!(
        speaking["d"],
        json!({"speaking": 1, "delay": 0, "ssrc": OWN_SSRC})
    );
    let transport = Transport::new(MODE, &KEY).unwrap();
    let mut decoder = Decoder::new().unwrap();
    let mut buffer = [0u8; 2048];
    let mut sequences = Vec::new();
    while sequences.len() < 3 {
        let len = timeout(WAIT, server.udp.recv(&mut buffer))
            .await
            .unwrap()
            .unwrap();
        if len == 8 {
            continue; // keepalive
        }
        let (header, opus) = transport.open(&buffer[..len]).unwrap();
        assert_eq!(
            (header.payload_type, header.ssrc),
            (OPUS_PAYLOAD_TYPE, OWN_SSRC)
        );
        assert_eq!(decoder.decode(Some(&opus)).unwrap().len(), FRAME_LEN);
        sequences.push((header.sequence, header.timestamp));
    }
    assert_eq!(sequences, vec![(1, 960), (2, 1920), (3, 2880)]);
    next_event(&mut client.events, |event| {
        *event
            == VoiceEvent::Speaking {
                user_id: Id(30),
                speaking: true,
            }
    })
    .await;

    // Someone else speaks; one packet is lost on the way.
    send_json(
        &mut socket,
        json!({"op": 5, "d": {"user_id": "55", "ssrc": 99, "speaking": 1}}),
    )
    .await;
    let mut encoder = Encoder::new().unwrap();
    let mut remote = Transport::new(MODE, &KEY).unwrap();
    let frame: [i16; FRAME_LEN] = tone().try_into().unwrap();
    learned(&mut socket).await;
    for sequence in [1u16, 2, 4, 5, 5] {
        let opus = encoder.encode(&frame).unwrap();
        let packet = remote.seal(
            OPUS_PAYLOAD_TYPE,
            sequence,
            u32::from(sequence) * 960,
            99,
            &opus,
        );
        server.udp.send_to(&packet, client_addr).await.unwrap();
    }
    next_event(&mut client.events, |event| {
        *event
            == VoiceEvent::Speaking {
                user_id: Id(55),
                speaking: true,
            }
    })
    .await;
    next_event(&mut client.events, |event| {
        *event
            == VoiceEvent::Speaking {
                user_id: Id(55),
                speaking: false,
            }
    })
    .await;
    // Five frames reached the mixer: four received and one concealed.
    let mut heard = vec![0i16; FRAME_LEN * 6];
    client.mixer.lock().unwrap().mix(&mut heard);
    assert!(level_db(&heard[FRAME_LEN..FRAME_LEN * 2]) > -20.0);
    assert!(heard[FRAME_LEN * 5..].iter().all(|sample| *sample == 0));
    assert!(
        heard[FRAME_LEN * 4..FRAME_LEN * 5]
            .iter()
            .any(|sample| *sample != 0)
    );

    // Silenced by the listener, they still count as speaking but nothing
    // of them is played.
    client.handle.set_user_gains(HashMap::from([(55, 0.0)]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    for sequence in [6u16, 7, 8, 9] {
        let opus = encoder.encode(&frame).unwrap();
        let packet = remote.seal(
            OPUS_PAYLOAD_TYPE,
            sequence,
            u32::from(sequence) * 960,
            99,
            &opus,
        );
        server.udp.send_to(&packet, client_addr).await.unwrap();
    }
    next_event(&mut client.events, |event| {
        *event
            == VoiceEvent::Speaking {
                user_id: Id(55),
                speaking: true,
            }
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut silenced = vec![1i16; FRAME_LEN * 4];
    client.mixer.lock().unwrap().mix(&mut silenced);
    assert!(silenced.iter().all(|sample| *sample == 0));
    client.handle.set_user_gains(HashMap::new());

    // Heartbeats acknowledge the last numbered message.
    let heartbeat = next_op(&mut socket, 3).await;
    assert_eq!(heartbeat["d"]["seq_ack"], 2);
    next_event(&mut client.events, |event| {
        matches!(event, VoiceEvent::Latency(_))
    })
    .await;

    // They leave: nothing of them stays behind.
    send_json(&mut socket, json!({"op": 13, "d": {"user_id": "55"}})).await;

    client.handle.disconnect();
    next_event(&mut client.events, |event| {
        *event == VoiceEvent::Ended(EndReason::Left)
    })
    .await;
}

#[tokio::test]
async fn being_removed_ends_the_call() {
    let server = Server::start().await;
    let mut client = join(server.params());
    let (mut socket, _) = server.handshake().await;
    next_event(&mut client.events, |event| *event == VoiceEvent::Connected).await;
    let close = CloseFrame {
        code: CloseCode::from(4014),
        reason: "".into(),
    };
    socket.close(Some(close)).await.unwrap();
    next_event(&mut client.events, |event| {
        *event == VoiceEvent::Ended(EndReason::Removed)
    })
    .await;
}

#[tokio::test]
async fn a_dropped_socket_is_resumed_and_media_keeps_flowing() {
    let server = Server::start().await;
    let mut client = join(server.params());
    let (socket, _) = server.handshake().await;
    next_event(&mut client.events, |event| *event == VoiceEvent::Connected).await;
    drop(socket);
    next_event(&mut client.events, |event| {
        *event == VoiceEvent::Reconnecting
    })
    .await;

    let mut socket = server.accept().await;
    let resume = next_json(&mut socket).await;
    assert_eq!(resume["op"], 7);
    assert_eq!(
        resume["d"],
        json!({"server_id": "10", "session_id": "session", "token": "voice-token", "seq_ack": 2})
    );
    send_json(
        &mut socket,
        json!({"op": 8, "d": {"heartbeat_interval": 200.0}}),
    )
    .await;
    send_json(&mut socket, json!({"op": 9, "d": null})).await;
    next_event(&mut client.events, |event| *event == VoiceEvent::Connected).await;

    client.frames.send(tone()).unwrap();
    let mut buffer = [0u8; 2048];
    loop {
        let len = timeout(WAIT, server.udp.recv(&mut buffer))
            .await
            .unwrap()
            .unwrap();
        if len > 8 {
            break;
        }
    }
}

#[tokio::test]
async fn a_lost_session_ends_the_call() {
    let server = Server::start().await;
    let mut client = join(server.params());
    let mut socket = server.accept().await;
    next_json(&mut socket).await;
    let close = CloseFrame {
        code: CloseCode::from(4006),
        reason: "".into(),
    };
    socket.close(Some(close)).await.unwrap();
    next_event(&mut client.events, |event| {
        *event == VoiceEvent::Ended(EndReason::SessionLost)
    })
    .await;
}

#[tokio::test]
async fn an_unreachable_server_can_still_be_left() {
    let mut params = Server::start().await.params();
    params.endpoint = "ws://127.0.0.1:1".to_owned();
    let mut client = join(params);
    next_event(&mut client.events, |event| {
        *event == VoiceEvent::Reconnecting
    })
    .await;
    drop(client.handle);
    next_event(&mut client.events, |event| {
        *event == VoiceEvent::Ended(EndReason::Left)
    })
    .await;
}

#[tokio::test]
async fn deafening_keeps_received_audio_out_of_the_mixer() {
    let server = Server::start().await;
    let mut params = server.params();
    params.deafened = true;
    let mut client = join(params);
    let (mut socket, client_addr) = server.handshake().await;
    next_event(&mut client.events, |event| *event == VoiceEvent::Connected).await;
    send_json(
        &mut socket,
        json!({"op": 5, "d": {"user_id": "55", "ssrc": 99, "speaking": 1}}),
    )
    .await;
    learned(&mut socket).await;
    let mut encoder = Encoder::new().unwrap();
    let mut remote = Transport::new(MODE, &KEY).unwrap();
    let frame: [i16; FRAME_LEN] = tone().try_into().unwrap();
    for sequence in 1u16..=4 {
        let opus = encoder.encode(&frame).unwrap();
        let packet = remote.seal(
            OPUS_PAYLOAD_TYPE,
            sequence,
            u32::from(sequence) * 960,
            99,
            &opus,
        );
        server.udp.send_to(&packet, client_addr).await.unwrap();
    }
    next_event(&mut client.events, |event| {
        matches!(event, VoiceEvent::Speaking { speaking: true, .. })
    })
    .await;
    let mut heard = vec![0i16; FRAME_LEN * 4];
    client.mixer.lock().unwrap().mix(&mut heard);
    assert!(heard.iter().all(|sample| *sample == 0));
}

/// A picture with a bright block that moves with `step`.
fn test_picture(width: usize, height: usize, step: usize) -> Vec<u8> {
    let mut bgra = vec![255u8; width * height * 4];
    for (index, pixel) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (index % width, index / width);
        let inside = (x + step * 16) % width < width / 3 && y < height / 2;
        pixel[..3].copy_from_slice(if inside {
            &[30, 60, 230]
        } else {
            &[40, 40, 40]
        });
    }
    bgra
}

/// Sends pictures as the video of `ssrc` until the client reports one.
async fn stream_video_until_seen(
    server: &Server,
    client_addr: std::net::SocketAddr,
    events: &mut UnboundedReceiver<VoiceEvent>,
    ssrc: u32,
) -> VoiceEvent {
    let mut encoder = VideoEncoder::new(320, 240, 30.0, 500_000, Content::Camera).unwrap();
    let mut transport = Transport::new(MODE, &KEY).unwrap();
    let mut sequence = 0u16;
    for step in 0..60usize {
        let frame = encoder.encode(&test_picture(320, 240, step)).unwrap();
        let payloads = h264::packetize(&frame);
        let last = payloads.len() - 1;
        for (index, payload) in payloads.iter().enumerate() {
            sequence = sequence.wrapping_add(1);
            let packet = transport.seal_video(
                H264_PAYLOAD_TYPE,
                index == last,
                sequence,
                step as u32 * 3000,
                ssrc,
                payload,
            );
            server.udp.send_to(&packet, client_addr).await.unwrap();
        }
        let seen = timeout(Duration::from_millis(40), async {
            loop {
                match events.recv().await {
                    Some(event @ VoiceEvent::PictureReady { .. }) => return event,
                    Some(_) => {}
                    None => panic!("the call ended early"),
                }
            }
        })
        .await;
        if let Ok(event) = seen {
            return event;
        }
    }
    panic!("no picture was reported");
}

#[tokio::test]
async fn the_video_of_others_is_asked_for_decoded_and_dropped_when_it_ends() {
    let server = Server::start().await;
    let mut params = server.params();
    params.want_video = true;
    let mut client = join(params);
    let (mut socket, client_addr) = server.handshake().await;
    next_event(&mut client.events, |event| *event == VoiceEvent::Connected).await;
    assert_eq!(next_op(&mut socket, 15).await["d"], json!({"any": 100}));

    send_json(
        &mut socket,
        json!({"op": 12, "d": {"user_id": "40", "audio_ssrc": 499, "video_ssrc": 500, "streams": [
            {"type": "video", "rid": "100", "ssrc": 500, "rtx_ssrc": 501, "active": true, "quality": 100}]}}),
    )
    .await;
    assert_eq!(
        next_op(&mut socket, 15).await["d"],
        json!({"any": 100, "500": 100})
    );
    assert_eq!(
        next_event(&mut client.events, |event| matches!(
            event,
            VoiceEvent::Video { .. }
        ))
        .await,
        VoiceEvent::Video {
            user_id: Id(40),
            on: true
        }
    );

    let seen = stream_video_until_seen(&server, client_addr, &mut client.events, 500).await;
    assert_eq!(seen, VoiceEvent::PictureReady { user_id: Id(40) });
    let picture = client.handle.pictures().take(Id(40)).unwrap();
    assert_eq!((picture.width, picture.height), (320, 240));
    // Bottom right is the dark ground of the test picture.
    let pixel = &picture.bgra[(230 * 320 + 310) * 4..][..3];
    assert!(pixel.iter().all(|value| *value < 90), "{pixel:?}");

    send_json(
        &mut socket,
        json!({"op": 12, "d": {"user_id": "40", "audio_ssrc": 499, "video_ssrc": 0, "streams": []}}),
    )
    .await;
    assert_eq!(
        next_event(&mut client.events, |event| matches!(
            event,
            VoiceEvent::Video { .. }
        ))
        .await,
        VoiceEvent::Video {
            user_id: Id(40),
            on: false
        }
    );
}

#[tokio::test]
async fn video_that_is_not_watched_is_switched_off_at_the_server() {
    let server = Server::start().await;
    let mut client = join(server.params());
    let (mut socket, _) = server.handshake().await;
    next_event(&mut client.events, |event| *event == VoiceEvent::Connected).await;
    next_op(&mut socket, 15).await;
    send_json(
        &mut socket,
        json!({"op": 12, "d": {"user_id": "40", "audio_ssrc": 499, "video_ssrc": 500}}),
    )
    .await;
    assert_eq!(
        next_op(&mut socket, 15).await["d"],
        json!({"any": 100, "500": 0})
    );
    client.handle.set_video_wanted(true);
    assert_eq!(
        next_op(&mut socket, 15).await["d"],
        json!({"any": 100, "500": 100})
    );
    // Whoever leaves takes their video along.
    send_json(&mut socket, json!({"op": 13, "d": {"user_id": "40"}})).await;
    assert_eq!(
        next_event(&mut client.events, |event| matches!(
            event,
            VoiceEvent::Video { on: false, .. }
        ))
        .await,
        VoiceEvent::Video {
            user_id: Id(40),
            on: false
        }
    );
}

#[tokio::test]
async fn own_video_is_announced_sent_and_withdrawn() {
    let server = Server::start().await;
    let mut client = join(server.params());
    let (mut socket, _) = server.handshake().await;
    next_event(&mut client.events, |event| *event == VoiceEvent::Connected).await;

    let shape = VideoShape {
        width: 320,
        height: 240,
        frames_per_second: 15,
        bits_per_second: 400_000,
    };
    let input = client.handle.start_video(shape, Content::Screen).unwrap();
    assert_eq!(input.size(), (320, 240));
    let announced = next_op(&mut socket, 12).await;
    assert_eq!(announced["d"]["audio_ssrc"], OWN_SSRC);
    assert_eq!(announced["d"]["video_ssrc"], OWN_VIDEO_SSRC);
    assert_eq!(announced["d"]["streams"][0]["active"], true);

    let transport = Transport::new(MODE, &KEY).unwrap();
    let mut depacketizer = Depacketizer::new();
    let mut decoder = VideoDecoder::new().unwrap();
    let mut buffer = [0u8; 2048];
    let mut shown = 0;
    let mut step = 0;
    while shown < 3 {
        assert!(input.push(test_picture(320, 240, step)));
        step += 1;
        assert!(step < 200, "no video arrived");
        let Ok(received) = timeout(Duration::from_millis(50), server.udp.recv(&mut buffer)).await
        else {
            continue;
        };
        let len = received.unwrap();
        if len == 8 || rtp::is_rtcp(&buffer[..len]) {
            continue;
        }
        let (header, payload) = transport.open(&buffer[..len]).unwrap();
        assert_eq!(
            (header.payload_type, header.ssrc),
            (H264_PAYLOAD_TYPE, OWN_VIDEO_SSRC)
        );
        if let Some(frame) =
            depacketizer.push(header.sequence, header.timestamp, header.marker, &payload)
            && let Ok(Some(picture)) = decoder.decode(&frame.data)
        {
            assert_eq!((picture.width, picture.height), (320, 240));
            shown += 1;
        }
    }

    drop(input);
    let withdrawn = next_op(&mut socket, 12).await;
    assert_eq!(withdrawn["d"]["video_ssrc"], 0);
    assert_eq!(withdrawn["d"]["streams"], json!([]));
}

#[tokio::test]
async fn a_watching_connection_sends_no_audio() {
    let server = Server::start().await;
    let mut params = server.params();
    params.listen_only = true;
    let mut client = join(params);
    let (mut socket, _) = server.handshake().await;
    next_event(&mut client.events, |event| *event == VoiceEvent::Connected).await;
    for _ in 0..5 {
        client.frames.send(tone()).unwrap();
    }
    learned(&mut socket).await;
    let mut buffer = [0u8; 2048];
    while let Ok(Ok(len)) = timeout(Duration::from_millis(50), server.udp.recv(&mut buffer)).await {
        assert_eq!(len, 8, "only keepalives may be sent");
    }
}

#[test]
fn the_microphone_is_amplified_without_wrapping() {
    let mut frame = [0i16; FRAME_LEN];
    frame[0] = 1000;
    frame[1] = -20_000;
    frame[2] = 20_000;
    let louder = amplify(&frame, 2.0);
    assert_eq!(&louder[..4], &[2000, i16::MIN, i16::MAX, 0]);
    let quieter = amplify(&frame, 0.5);
    assert_eq!(&quieter[..3], &[500, -10_000, 10_000]);
}
