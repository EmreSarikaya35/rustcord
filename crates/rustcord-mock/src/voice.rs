//! A stand-in for a voice server, without end-to-end encryption.
//!
//! It walks a client through the handshake, answers address discovery on a
//! UDP socket and then plays a quiet melody as one of the people in the
//! channel, so that receiving, mixing and speaking indicators can be
//! exercised offline.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use rustcord_voice::codec::{Encoder, FRAME_LEN, SAMPLE_RATE};
use rustcord_voice::discovery;
use rustcord_voice::payload::OPUS_PAYLOAD_TYPE;
use rustcord_voice::rtp::Transport;
use serde_json::{Value, json};
use tokio::net::UdpSocket;

const KEY: [u8; 32] = [42; 32];
const CLIENT_SSRC: u32 = 1000;
/// The stream of the person who "speaks" in the mock channel.
const SPEAKER_SSRC: u32 = 2005;
const SPEAKER: &str = "5";
const NOTES: [f32; 8] = [392.0, 440.0, 523.3, 587.3, 523.3, 440.0, 392.0, 329.6];

#[derive(Clone)]
pub struct VoiceServer {
    udp: Arc<UdpSocket>,
    /// Where the connected client's media comes from, once it has asked.
    client: Arc<Mutex<Option<SocketAddr>>>,
    port: u16,
}

impl VoiceServer {
    /// Binds the media socket and starts answering address discovery.
    pub async fn start(port: u16) -> std::io::Result<Self> {
        let udp = Arc::new(UdpSocket::bind(("127.0.0.1", port)).await?);
        let server = Self {
            udp,
            client: Arc::default(),
            port,
        };
        let listener = server.clone();
        tokio::spawn(async move {
            let mut buffer = [0u8; 2048];
            loop {
                let Ok((len, from)) = listener.udp.recv_from(&mut buffer).await else {
                    continue;
                };
                if len != discovery::PACKET_LEN || buffer[..2] != [0, 1] {
                    continue; // media or keepalives from the client
                }
                let mut response = [0u8; discovery::PACKET_LEN];
                response[..4].copy_from_slice(&[0, 2, 0, 70]);
                response[4..8].copy_from_slice(&buffer[4..8]);
                let address = from.ip().to_string();
                response[8..8 + address.len()].copy_from_slice(address.as_bytes());
                response[72..].copy_from_slice(&from.port().to_be_bytes());
                let _ = listener.udp.send_to(&response, from).await;
                if let Ok(mut client) = listener.client.lock() {
                    *client = Some(from);
                }
            }
        });
        Ok(server)
    }

    pub async fn session(self, socket: WebSocket) {
        let (mut sink, mut stream) = socket.split();
        let mut speaker: Option<tokio::task::JoinHandle<()>> = None;
        while let Some(Ok(Message::Text(text))) = stream.next().await {
            let Ok(frame) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let d = &frame["d"];
            let replies = match frame["op"].as_u64() {
                Some(0) => vec![
                    json!({"op": 8, "d": {"v": 8, "heartbeat_interval": 5000.0}}),
                    json!({"op": 2, "seq": 1, "d": {
                        "ssrc": CLIENT_SSRC, "ip": "127.0.0.1", "port": self.port,
                        "modes": ["aead_aes256_gcm_rtpsize", "aead_xchacha20_poly1305_rtpsize"]
                    }}),
                ],
                Some(1) => {
                    let mode = d["data"]["mode"].as_str().unwrap_or_default().to_owned();
                    if let Some(old) =
                        speaker.replace(tokio::spawn(self.clone().speak(mode.clone())))
                    {
                        old.abort();
                    }
                    vec![
                        json!({"op": 4, "seq": 2, "d": {"mode": mode, "secret_key": KEY, "dave_protocol_version": 0}}),
                        json!({"op": 11, "seq": 3, "d": {"user_ids": [SPEAKER, "6"]}}),
                        json!({"op": 5, "seq": 4, "d": {"user_id": SPEAKER, "ssrc": SPEAKER_SSRC, "speaking": 1}}),
                    ]
                }
                Some(3) => vec![json!({"op": 6, "d": {"t": d["t"]}})],
                Some(7) => vec![
                    json!({"op": 8, "d": {"v": 8, "heartbeat_interval": 5000.0}}),
                    json!({"op": 9, "d": null}),
                ],
                _ => Vec::new(),
            };
            for reply in replies {
                if sink.send(Message::text(reply.to_string())).await.is_err() {
                    break;
                }
            }
        }
        if let Some(speaker) = speaker {
            speaker.abort();
        }
    }

    /// Plays two seconds of melody, pauses for three, and repeats.
    async fn speak(self, mode: String) {
        let (Ok(mut transport), Ok(mut encoder)) = (Transport::new(&mode, &KEY), Encoder::new())
        else {
            return;
        };
        let mut ticker = tokio::time::interval(Duration::from_millis(20));
        let (mut sequence, mut timestamp, mut sample) = (0u16, 0u32, 0u64);
        loop {
            for _ in 0..100 {
                ticker.tick().await;
                let mut pcm = [0i16; FRAME_LEN];
                for pair in pcm.as_chunks_mut::<2>().0 {
                    let time = sample as f32 / SAMPLE_RATE as f32;
                    let note = NOTES[(time / 0.25) as usize % NOTES.len()];
                    // Each note fades in and out so that it does not click.
                    let within = (time % 0.25) / 0.25;
                    let envelope = (within * std::f32::consts::PI).sin();
                    let value = (time * note * std::f32::consts::TAU).sin() * 0.08 * envelope;
                    pair.fill((value * f32::from(i16::MAX)) as i16);
                    sample += 1;
                }
                sequence = sequence.wrapping_add(1);
                timestamp = timestamp.wrapping_add(FRAME_LEN as u32 / 2);
                let (Ok(opus), Some(client)) = (
                    encoder.encode(&pcm),
                    self.client.lock().ok().and_then(|c| *c),
                ) else {
                    continue;
                };
                let packet =
                    transport.seal(OPUS_PAYLOAD_TYPE, sequence, timestamp, SPEAKER_SSRC, &opus);
                let _ = self.udp.send_to(&packet, client).await;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
            timestamp = timestamp.wrapping_add(3 * SAMPLE_RATE);
            ticker.reset();
        }
    }
}
