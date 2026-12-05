//! Messages of the voice gateway (version 8).
//!
//! Most are JSON text frames shaped `{"op", "d", "seq"?}`. The messages that
//! carry MLS data for end-to-end encryption are binary: from the server
//! `seq (u16) | op (u8) | body`, to the server `op (u8) | body`.

use crate::secret::Secret;
use rustcord_proto::Id;
use serde::Deserialize;
use serde_json::{Value, json};

/// The gateway version this module speaks.
pub const VERSION: u8 = 8;

/// The Opus payload type announced to the server.
pub const OPUS_PAYLOAD_TYPE: u8 = 120;

/// Transport encryption modes this client implements, best first.
pub const MODES: [&str; 2] = ["aead_aes256_gcm_rtpsize", "aead_xchacha20_poly1305_rtpsize"];

/// What the client sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Identify {
        server_id: Id,
        user_id: Id,
        session_id: String,
        token: Secret<String>,
        max_dave_version: u16,
    },
    Resume {
        server_id: Id,
        session_id: String,
        token: Secret<String>,
        seq_ack: Option<u16>,
    },
    SelectProtocol {
        address: String,
        port: u16,
        mode: String,
    },
    Heartbeat {
        nonce: u64,
        seq_ack: Option<u16>,
    },
    Speaking {
        speaking: bool,
        ssrc: u32,
    },
    /// The client finished preparing a transition of the encryption state.
    TransitionReady {
        transition_id: u16,
    },
    /// The client could not process a commit or welcome and asks to be
    /// removed from and added back to the group.
    InvalidCommitWelcome {
        transition_id: u16,
    },
    KeyPackage(Vec<u8>),
    CommitWelcome {
        commit: Vec<u8>,
        welcome: Option<Vec<u8>>,
    },
}

/// A frame ready to put on the socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    Binary(Vec<u8>),
}

impl Command {
    pub fn encode(&self) -> Frame {
        let text = |op: u8, d: Value| Frame::Text(json!({"op": op, "d": d}).to_string());
        match self {
            Command::Identify {
                server_id,
                user_id,
                session_id,
                token,
                max_dave_version,
            } => text(
                0,
                json!({
                    "server_id": server_id.to_string(),
                    "user_id": user_id.to_string(),
                    "session_id": session_id,
                    "token": token.as_str(),
                    "video": false,
                    "max_dave_protocol_version": max_dave_version,
                }),
            ),
            Command::Resume {
                server_id,
                session_id,
                token,
                seq_ack,
            } => text(
                7,
                json!({
                    "server_id": server_id.to_string(),
                    "session_id": session_id,
                    "token": token.as_str(),
                    "seq_ack": seq_ack,
                }),
            ),
            Command::SelectProtocol {
                address,
                port,
                mode,
            } => text(
                1,
                json!({
                    "protocol": "udp",
                    "data": {"address": address, "port": port, "mode": mode},
                    "codecs": [{
                        "name": "opus",
                        "type": "audio",
                        "priority": 1000,
                        "payload_type": OPUS_PAYLOAD_TYPE,
                    }],
                }),
            ),
            Command::Heartbeat { nonce, seq_ack } => {
                text(3, json!({"t": nonce, "seq_ack": seq_ack}))
            }
            Command::Speaking { speaking, ssrc } => text(
                5,
                json!({"speaking": u8::from(*speaking), "delay": 0, "ssrc": ssrc}),
            ),
            Command::TransitionReady { transition_id } => {
                text(23, json!({"transition_id": transition_id}))
            }
            Command::InvalidCommitWelcome { transition_id } => {
                text(31, json!({"transition_id": transition_id}))
            }
            Command::KeyPackage(package) => {
                let mut bytes = vec![26];
                bytes.extend_from_slice(package);
                Frame::Binary(bytes)
            }
            Command::CommitWelcome { commit, welcome } => {
                let mut bytes = vec![28];
                bytes.extend_from_slice(commit);
                if let Some(welcome) = welcome {
                    bytes.extend_from_slice(welcome);
                }
                Frame::Binary(bytes)
            }
        }
    }
}

/// What the server sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Hello {
        heartbeat_interval_ms: u64,
    },
    Ready {
        ssrc: u32,
        ip: String,
        port: u16,
        modes: Vec<String>,
    },
    SessionDescription {
        mode: String,
        secret_key: Secret<Vec<u8>>,
        dave_version: u16,
    },
    Speaking {
        user_id: Id,
        ssrc: u32,
        speaking: bool,
    },
    HeartbeatAck,
    Resumed,
    ClientsConnect(Vec<Id>),
    ClientDisconnect(Id),
    /// The call will move to another encryption protocol version; 0 turns
    /// end-to-end encryption off.
    PrepareTransition {
        transition_id: u16,
        protocol_version: u16,
    },
    ExecuteTransition {
        transition_id: u16,
    },
    PrepareEpoch {
        epoch: u64,
        protocol_version: u16,
    },
    ExternalSender(Vec<u8>),
    Proposals {
        /// `false` appends the proposals, `true` revokes them.
        revoke: bool,
        data: Vec<u8>,
    },
    AnnounceCommit {
        transition_id: u16,
        commit: Vec<u8>,
    },
    Welcome {
        transition_id: u16,
        welcome: Vec<u8>,
    },
    /// Anything this client has no use for.
    Other(u8),
}

/// A decoded server frame with its sequence number, when it had one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub seq: Option<u16>,
    pub message: Message,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    #[error("the frame is not valid JSON")]
    Json,
    #[error("the frame is too short")]
    Short,
    #[error("message {op} is missing `{field}`")]
    Field { op: u8, field: &'static str },
}

fn snowflake(value: &Value) -> Option<Id> {
    match value {
        Value::String(text) => text.parse().ok().map(Id),
        Value::Number(number) => number.as_u64().map(Id),
        _ => None,
    }
}

pub fn decode_text(text: &str) -> Result<Received, DecodeError> {
    #[derive(Deserialize)]
    struct Envelope {
        op: u8,
        #[serde(default)]
        d: Value,
        #[serde(default)]
        seq: Option<u16>,
    }
    let Envelope { op, d, seq } = serde_json::from_str(text).map_err(|_| DecodeError::Json)?;
    let number = |field: &'static str| {
        d.get(field)
            .and_then(Value::as_u64)
            .ok_or(DecodeError::Field { op, field })
    };
    let string = |field: &'static str| {
        d.get(field)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(DecodeError::Field { op, field })
    };
    let message = match op {
        8 => Message::Hello {
            heartbeat_interval_ms: d.get("heartbeat_interval").and_then(Value::as_f64).ok_or(
                DecodeError::Field {
                    op,
                    field: "heartbeat_interval",
                },
            )? as u64,
        },
        2 => Message::Ready {
            ssrc: number("ssrc")? as u32,
            ip: string("ip")?,
            port: number("port")? as u16,
            modes: d
                .get("modes")
                .and_then(Value::as_array)
                .map(|modes| {
                    modes
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        },
        4 => Message::SessionDescription {
            mode: string("mode")?,
            secret_key: d
                .get("secret_key")
                .and_then(Value::as_array)
                .map(|key| {
                    key.iter()
                        .filter_map(Value::as_u64)
                        .map(|byte| byte as u8)
                        .collect::<Vec<u8>>()
                        .into()
                })
                .ok_or(DecodeError::Field {
                    op,
                    field: "secret_key",
                })?,
            dave_version: d
                .get("dave_protocol_version")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u16,
        },
        5 => Message::Speaking {
            user_id: d
                .get("user_id")
                .and_then(snowflake)
                .ok_or(DecodeError::Field {
                    op,
                    field: "user_id",
                })?,
            ssrc: number("ssrc")? as u32,
            speaking: number("speaking").unwrap_or(1) & 1 == 1,
        },
        6 => Message::HeartbeatAck,
        9 => Message::Resumed,
        11 => Message::ClientsConnect(
            d.get("user_ids")
                .and_then(Value::as_array)
                .map(|ids| ids.iter().filter_map(snowflake).collect())
                .unwrap_or_default(),
        ),
        13 => Message::ClientDisconnect(d.get("user_id").and_then(snowflake).ok_or(
            DecodeError::Field {
                op,
                field: "user_id",
            },
        )?),
        21 => Message::PrepareTransition {
            transition_id: number("transition_id")? as u16,
            protocol_version: number("protocol_version")? as u16,
        },
        22 => Message::ExecuteTransition {
            transition_id: number("transition_id")? as u16,
        },
        24 => Message::PrepareEpoch {
            epoch: number("epoch")?,
            protocol_version: number("protocol_version")? as u16,
        },
        other => Message::Other(other),
    };
    Ok(Received { seq, message })
}

pub fn decode_binary(bytes: &[u8]) -> Result<Received, DecodeError> {
    let [seq_high, seq_low, op, body @ ..] = bytes else {
        return Err(DecodeError::Short);
    };
    let with_transition = |body: &[u8]| match body {
        [high, low, rest @ ..] => Ok((u16::from_be_bytes([*high, *low]), rest.to_vec())),
        _ => Err(DecodeError::Short),
    };
    let message = match op {
        25 => Message::ExternalSender(body.to_vec()),
        27 => {
            let [kind, data @ ..] = body else {
                return Err(DecodeError::Short);
            };
            Message::Proposals {
                revoke: *kind == 1,
                data: data.to_vec(),
            }
        }
        29 => {
            let (transition_id, commit) = with_transition(body)?;
            Message::AnnounceCommit {
                transition_id,
                commit,
            }
        }
        30 => {
            let (transition_id, welcome) = with_transition(body)?;
            Message::Welcome {
                transition_id,
                welcome,
            }
        }
        other => Message::Other(*other),
    };
    Ok(Received {
        seq: Some(u16::from_be_bytes([*seq_high, *seq_low])),
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json_of(command: Command) -> Value {
        match command.encode() {
            Frame::Text(text) => serde_json::from_str(&text).unwrap(),
            Frame::Binary(_) => panic!("expected text"),
        }
    }

    #[test]
    fn identify_announces_end_to_end_encryption() {
        let value = json_of(Command::Identify {
            server_id: Id(1),
            user_id: Id(2),
            session_id: "s".into(),
            token: "t".into(),
            max_dave_version: 1,
        });
        assert_eq!(
            value,
            json!({"op": 0, "d": {"server_id": "1", "user_id": "2", "session_id": "s", "token": "t",
                "video": false, "max_dave_protocol_version": 1}})
        );
    }

    #[test]
    fn select_protocol_offers_opus_over_udp() {
        let value = json_of(Command::SelectProtocol {
            address: "203.0.113.7".into(),
            port: 50_000,
            mode: MODES[0].into(),
        });
        assert_eq!(value["op"], 1);
        assert_eq!(value["d"]["protocol"], "udp");
        assert_eq!(
            value["d"]["data"],
            json!({"address": "203.0.113.7", "port": 50_000, "mode": "aead_aes256_gcm_rtpsize"})
        );
        assert_eq!(value["d"]["codecs"][0]["payload_type"], 120);
    }

    #[test]
    fn heartbeat_and_speaking() {
        assert_eq!(
            json_of(Command::Heartbeat {
                nonce: 7,
                seq_ack: Some(3)
            }),
            json!({"op": 3, "d": {"t": 7, "seq_ack": 3}})
        );
        assert_eq!(
            json_of(Command::Speaking {
                speaking: true,
                ssrc: 9
            }),
            json!({"op": 5, "d": {"speaking": 1, "delay": 0, "ssrc": 9}})
        );
    }

    #[test]
    fn binary_commands_start_with_their_opcode() {
        assert_eq!(
            Command::KeyPackage(vec![1, 2]).encode(),
            Frame::Binary(vec![26, 1, 2])
        );
        assert_eq!(
            Command::CommitWelcome {
                commit: vec![1],
                welcome: Some(vec![2, 3])
            }
            .encode(),
            Frame::Binary(vec![28, 1, 2, 3])
        );
    }

    #[test]
    fn decodes_the_handshake() {
        let hello = decode_text(r#"{"op":8,"d":{"v":8,"heartbeat_interval":13750.0}}"#).unwrap();
        assert_eq!(
            hello.message,
            Message::Hello {
                heartbeat_interval_ms: 13_750
            }
        );

        let ready = decode_text(
            r#"{"op":2,"seq":1,"d":{"ssrc":5,"ip":"198.51.100.2","port":50001,
                "modes":["aead_xchacha20_poly1305_rtpsize"],"experiments":[]}}"#,
        )
        .unwrap();
        assert_eq!(ready.seq, Some(1));
        assert_eq!(
            ready.message,
            Message::Ready {
                ssrc: 5,
                ip: "198.51.100.2".into(),
                port: 50_001,
                modes: vec!["aead_xchacha20_poly1305_rtpsize".into()],
            }
        );

        let description = decode_text(
            r#"{"op":4,"d":{"mode":"aead_aes256_gcm_rtpsize","secret_key":[1,2,255],
                "audio_codec":"opus","dave_protocol_version":1}}"#,
        )
        .unwrap();
        assert_eq!(
            description.message,
            Message::SessionDescription {
                mode: "aead_aes256_gcm_rtpsize".into(),
                secret_key: vec![1, 2, 255].into(),
                dave_version: 1,
            }
        );
    }

    #[test]
    fn decodes_people_and_transitions() {
        let message = |text: &str| decode_text(text).unwrap().message;
        assert_eq!(
            message(r#"{"op":5,"d":{"user_id":"42","ssrc":7,"speaking":1}}"#),
            Message::Speaking {
                user_id: Id(42),
                ssrc: 7,
                speaking: true
            }
        );
        assert_eq!(
            message(r#"{"op":11,"d":{"user_ids":["1","2"]}}"#),
            Message::ClientsConnect(vec![Id(1), Id(2)])
        );
        assert_eq!(
            message(r#"{"op":13,"d":{"user_id":"3"}}"#),
            Message::ClientDisconnect(Id(3))
        );
        assert_eq!(
            message(r#"{"op":21,"d":{"transition_id":4,"protocol_version":0}}"#),
            Message::PrepareTransition {
                transition_id: 4,
                protocol_version: 0
            }
        );
        assert_eq!(
            message(r#"{"op":22,"d":{"transition_id":4}}"#),
            Message::ExecuteTransition { transition_id: 4 }
        );
        assert_eq!(
            message(r#"{"op":24,"d":{"epoch":1,"protocol_version":1}}"#),
            Message::PrepareEpoch {
                epoch: 1,
                protocol_version: 1
            }
        );
        assert_eq!(message(r#"{"op":18,"d":{}}"#), Message::Other(18));
    }

    #[test]
    fn decodes_binary_frames() {
        assert_eq!(
            decode_binary(&[0, 9, 25, 7, 7]).unwrap(),
            Received {
                seq: Some(9),
                message: Message::ExternalSender(vec![7, 7])
            }
        );
        assert_eq!(
            decode_binary(&[0, 1, 27, 1, 5]).unwrap().message,
            Message::Proposals {
                revoke: true,
                data: vec![5]
            }
        );
        assert_eq!(
            decode_binary(&[0, 1, 29, 1, 2, 8]).unwrap().message,
            Message::AnnounceCommit {
                transition_id: 258,
                commit: vec![8]
            }
        );
        assert_eq!(
            decode_binary(&[0, 1, 30, 0, 3, 8, 9]).unwrap().message,
            Message::Welcome {
                transition_id: 3,
                welcome: vec![8, 9]
            }
        );
        assert_eq!(decode_binary(&[0, 1]), Err(DecodeError::Short));
    }

    #[test]
    fn missing_fields_are_reported() {
        assert_eq!(
            decode_text(r#"{"op":2,"d":{"ssrc":5}}"#),
            Err(DecodeError::Field { op: 2, field: "ip" })
        );
        assert_eq!(decode_text("nope"), Err(DecodeError::Json));
    }
}
