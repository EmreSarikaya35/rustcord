//! A stand-in for a voice server, without end-to-end encryption.
//!
//! It walks a client through the handshake, answers address discovery on a
//! UDP socket and then plays a quiet melody and shows a camera picture as
//! one of the people in the channel, so that receiving, mixing, speaking
//! indicators and video can be exercised offline. A second kind of session
//! stands in for a shared screen.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use rustcord_voice::codec::{Encoder, FRAME_LEN, SAMPLE_RATE};
use rustcord_voice::discovery;
use rustcord_voice::payload::{H264_PAYLOAD_TYPE, OPUS_PAYLOAD_TYPE};
use rustcord_voice::rtp::Transport;
use rustcord_voice::video::codec::{Content, VideoEncoder};
use rustcord_voice::video::h264;
use serde_json::{Value, json};
use tokio::net::UdpSocket;

const KEY: [u8; 32] = [42; 32];
/// The stream of the person who "speaks" in the mock channel.
const SPEAKER_SSRC: u32 = 2005;
const SPEAKER: &str = "5";
/// The speaker's camera.
const CAMERA_SSRC: u32 = 3005;
/// The person who shares a screen, and the stream it comes on.
pub const STREAMER: &str = "6";
const SCREEN_SSRC: u32 = 4006;

/// What a session stands in for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A voice channel: melody and camera of the speaker.
    Call,
    /// Someone's shared screen.
    Stream,
}
const NOTES: [f32; 8] = [392.0, 440.0, 523.3, 587.3, 523.3, 440.0, 392.0, 329.6];

#[derive(Clone)]
pub struct VoiceServer {
    udp: Arc<UdpSocket>,
    /// Where each connected client's media comes from, by the stream id
    /// it was given, once it has asked.
    clients: Arc<Mutex<HashMap<u32, SocketAddr>>>,
    next_ssrc: Arc<AtomicU32>,
    port: u16,
}

impl VoiceServer {
    /// Binds the media socket and starts answering address discovery.
    pub async fn start(port: u16) -> std::io::Result<Self> {
        let udp = Arc::new(UdpSocket::bind(("127.0.0.1", port)).await?);
        let server = Self {
            udp,
            clients: Arc::default(),
            next_ssrc: Arc::new(AtomicU32::new(1000)),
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
                let ssrc = u32::from_be_bytes([buffer[4], buffer[5], buffer[6], buffer[7]]);
                if let Ok(mut clients) = listener.clients.lock() {
                    clients.insert(ssrc, from);
                }
            }
        });
        Ok(server)
    }

    pub async fn session(self, socket: WebSocket, kind: Kind) {
        let (mut sink, mut stream) = socket.split();
        let mut players: Vec<tokio::task::JoinHandle<()>> = Vec::new();
        // Ten stream ids per client: audio, video, retransmissions.
        let ssrc = self.next_ssrc.fetch_add(10, Ordering::Relaxed);
        let video_wanted = Arc::new(AtomicBool::new(false));
        let (video_ssrc, video_user) = match kind {
            Kind::Call => (CAMERA_SSRC, SPEAKER),
            Kind::Stream => (SCREEN_SSRC, STREAMER),
        };
        while let Some(Ok(Message::Text(text))) = stream.next().await {
            let Ok(frame) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let d = &frame["d"];
            let replies = match frame["op"].as_u64() {
                Some(0) => vec![
                    json!({"op": 8, "d": {"v": 8, "heartbeat_interval": 5000.0}}),
                    json!({"op": 2, "seq": 1, "d": {
                        "ssrc": ssrc, "ip": "127.0.0.1", "port": self.port,
                        "modes": ["aead_aes256_gcm_rtpsize", "aead_xchacha20_poly1305_rtpsize"],
                        "streams": [{"type": "video", "rid": "100", "ssrc": ssrc + 1, "rtx_ssrc": ssrc + 2,
                            "active": false, "quality": 100}]
                    }}),
                ],
                Some(1) => {
                    let mode = d["data"]["mode"].as_str().unwrap_or_default().to_owned();
                    for old in players.drain(..) {
                        old.abort();
                    }
                    let mut replies = vec![
                        json!({"op": 4, "seq": 2, "d": {"mode": mode, "secret_key": KEY,
                            "audio_codec": "opus", "video_codec": "H264", "dave_protocol_version": 0}}),
                    ];
                    if kind == Kind::Call {
                        players.push(tokio::spawn(self.clone().speak(mode.clone(), ssrc)));
                        replies.push(
                            json!({"op": 11, "seq": 3, "d": {"user_ids": [SPEAKER, STREAMER]}}),
                        );
                        replies.push(json!({"op": 5, "seq": 4, "d": {"user_id": SPEAKER, "ssrc": SPEAKER_SSRC, "speaking": 1}}));
                    }
                    players.push(tokio::spawn(self.clone().show(
                        mode,
                        ssrc,
                        kind,
                        video_wanted.clone(),
                    )));
                    replies.push(json!({"op": 12, "seq": 5, "d": {
                        "user_id": video_user, "audio_ssrc": if kind == Kind::Call { SPEAKER_SSRC } else { 0 },
                        "video_ssrc": video_ssrc,
                        "streams": [{"type": "video", "rid": "100", "ssrc": video_ssrc, "rtx_ssrc": video_ssrc + 1,
                            "active": true, "quality": 100}]
                    }}));
                    replies
                }
                Some(3) => vec![json!({"op": 6, "d": {"t": d["t"]}})],
                Some(7) => vec![
                    json!({"op": 8, "d": {"v": 8, "heartbeat_interval": 5000.0}}),
                    json!({"op": 9, "d": null}),
                ],
                // What the client wants to receive: the entry for the video
                // stream wins over the one for everything.
                Some(15) => {
                    let wanted = d[video_ssrc.to_string()]
                        .as_u64()
                        .or(d["any"].as_u64())
                        .unwrap_or(0);
                    video_wanted.store(wanted > 0, Ordering::Relaxed);
                    Vec::new()
                }
                _ => Vec::new(),
            };
            for reply in replies {
                if sink.send(Message::text(reply.to_string())).await.is_err() {
                    break;
                }
            }
        }
        for player in players {
            player.abort();
        }
        if let Ok(mut clients) = self.clients.lock() {
            clients.remove(&ssrc);
        }
    }

    fn client(&self, ssrc: u32) -> Option<SocketAddr> {
        self.clients.lock().ok()?.get(&ssrc).copied()
    }

    /// Sends moving pictures, as a camera or a shared screen, while the
    /// client wants them.
    async fn show(self, mode: String, client_ssrc: u32, kind: Kind, wanted: Arc<AtomicBool>) {
        let (width, height, ssrc, content, rate) = match kind {
            Kind::Call => (480usize, 360usize, CAMERA_SSRC, Content::Camera, 15u64),
            Kind::Stream => (960, 540, SCREEN_SSRC, Content::Screen, 10),
        };
        let Ok(mut transport) = Transport::new(&mode, &KEY) else {
            return;
        };
        let Ok(mut encoder) = VideoEncoder::new(width, height, rate as f32, 1_200_000, content)
        else {
            return;
        };
        let mut ticker = tokio::time::interval(Duration::from_millis(1000 / rate));
        let (mut sequence, mut step, mut was_wanted) = (0u16, 0u64, false);
        loop {
            ticker.tick().await;
            step += 1;
            let now_wanted = wanted.load(Ordering::Relaxed);
            let Some(client) = self.client(client_ssrc).filter(|_| now_wanted) else {
                was_wanted = false;
                continue;
            };
            // A new viewer needs a frame that stands on its own, and so
            // does one who lost a packet: offer one every two seconds.
            if !was_wanted || step % (rate * 2) == 0 {
                encoder.request_keyframe();
            }
            was_wanted = true;
            let picture = match kind {
                Kind::Call => camera_picture(width, height, step),
                Kind::Stream => screen_picture(width, height, step),
            };
            let Ok(frame) = encoder.encode(&picture) else {
                continue;
            };
            let payloads = h264::packetize(&frame);
            let last = payloads.len().saturating_sub(1);
            for (index, payload) in payloads.iter().enumerate() {
                sequence = sequence.wrapping_add(1);
                let packet = transport.seal_video(
                    H264_PAYLOAD_TYPE,
                    index == last,
                    sequence,
                    (step * 90_000 / rate) as u32,
                    ssrc,
                    payload,
                );
                let _ = self.udp.send_to(&packet, client).await;
            }
        }
    }

    /// Plays two seconds of melody, pauses for three, and repeats.
    async fn speak(self, mode: String, client_ssrc: u32) {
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
                let (Ok(opus), Some(client)) = (encoder.encode(&pcm), self.client(client_ssrc))
                else {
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

fn put(picture: &mut [u8], width: usize, x: usize, y: usize, color: [u8; 3]) {
    if let Some(pixel) = picture.get_mut((y * width + x) * 4..(y * width + x) * 4 + 3) {
        pixel.copy_from_slice(&color);
    }
}

/// A webcam-like picture: a head and shoulders that sway in front of a
/// wall, in blue, green, red, alpha order.
fn camera_picture(width: usize, height: usize, step: u64) -> Vec<u8> {
    let mut picture = vec![255u8; width * height * 4];
    let sway = ((step as f32 / 12.0).sin() * width as f32 * 0.06) as isize;
    let center_x = (width / 2) as isize + sway;
    let head_y = (height as f32 * 0.42) as isize;
    let head = (height as f32 * 0.2) as isize;
    for y in 0..height {
        for x in 0..width {
            let (dx, dy) = (x as isize - center_x, y as isize - head_y);
            let shade = (y * 40 / height) as u8;
            let mut color = [70 + shade, 52 + shade / 2, 44 + shade / 3];
            // Shoulders: half an ellipse below the head.
            let (sx, sy) = (
                dx as f32 / (head as f32 * 2.2),
                (y as f32 - height as f32) / (height as f32 * 0.42),
            );
            if sx * sx + sy * sy < 1.0 {
                color = [150, 90, 60];
            }
            if dx * dx + dy * dy < head * head {
                color = [140, 170, 225];
            }
            put(&mut picture, width, x, y, color);
        }
    }
    picture
}

/// A desktop-like picture: two windows on a dark ground and a pointer that
/// moves across them.
fn screen_picture(width: usize, height: usize, step: u64) -> Vec<u8> {
    let mut picture = vec![255u8; width * height * 4];
    let pointer_x = (step as usize * 9) % width;
    let pointer_y = height / 4 + ((step as f32 / 9.0).sin() * height as f32 * 0.15) as usize;
    for y in 0..height {
        for x in 0..width {
            let mut color = [48, 34, 30];
            let in_box = |left: usize, top: usize, w: usize, h: usize| {
                x >= left && x < left + w && y >= top && y < top + h
            };
            // An editor window with a title bar and lines of "text".
            if in_box(width / 16, height / 10, width / 2, height * 7 / 10) {
                color = [46, 40, 38];
                if y < height / 10 + 24 {
                    color = [70, 60, 56];
                } else if (y - height / 10) % 18 < 6 && x < width / 16 + 40 + (y * 37 % (width / 3))
                {
                    color = [200, 190, 150];
                }
            }
            // A terminal window.
            if in_box(width * 5 / 8, height / 4, width / 3, height / 2) {
                color = [20, 20, 20];
                if (y - height / 4) % 16 < 5 && x < width * 5 / 8 + 20 + (y * 53 % (width / 5)) {
                    color = [110, 220, 120];
                }
            }
            if x.abs_diff(pointer_x) < 7 && y.abs_diff(pointer_y) < 7 {
                color = [255, 255, 255];
            }
            put(&mut picture, width, x, y, color);
        }
    }
    picture
}
