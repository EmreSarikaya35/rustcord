use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ProtoError;
use crate::gateway::Opcode;

/// A frame received from the gateway.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Incoming {
    pub op: Opcode,
    #[serde(default)]
    pub d: Value,
    #[serde(default)]
    pub s: Option<u64>,
    #[serde(default)]
    pub t: Option<String>,
}

impl Incoming {
    pub fn parse(text: &str) -> Result<Self, ProtoError> {
        let value: Value = serde_json::from_str(text)?;
        if !value.is_object() {
            return Err(ProtoError::FrameNotAnObject);
        }
        Ok(serde_json::from_value(value)?)
    }

    /// The heartbeat interval carried by a `Hello` frame.
    pub fn heartbeat_interval_ms(&self) -> Option<u64> {
        self.d.get("heartbeat_interval")?.as_u64()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Identify {
    pub token: String,
    pub properties: IdentifyProperties,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<u32>,
    pub compress: bool,
}

impl fmt::Debug for Identify {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identify")
            .field("token", &"<redacted>")
            .field("properties", &self.properties)
            .field("capabilities", &self.capabilities)
            .field("compress", &self.compress)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IdentifyProperties {
    pub os: String,
    pub browser: String,
    pub device: String,
}

/// A frame sent to the gateway.
#[derive(Clone, PartialEq, Eq)]
pub enum Outgoing {
    Heartbeat(Option<u64>),
    Identify(Identify),
    Resume {
        token: String,
        session_id: String,
        seq: u64,
    },
}

impl Outgoing {
    pub fn to_json(&self) -> String {
        let (op, d) = match self {
            Self::Heartbeat(seq) => (Opcode::Heartbeat, json!(seq)),
            Self::Identify(identify) => (Opcode::Identify, json!(identify)),
            Self::Resume {
                token,
                session_id,
                seq,
            } => (
                Opcode::Resume,
                json!({"token": token, "session_id": session_id, "seq": seq}),
            ),
        };
        // Built by hand so that `op` always comes first, which keeps frames
        // easy to read in logs and stable in tests.
        format!(r#"{{"op":{},"d":{}}}"#, op.raw(), d)
    }
}

impl fmt::Debug for Outgoing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Heartbeat(seq) => f.debug_tuple("Heartbeat").field(seq).finish(),
            Self::Identify(identify) => f.debug_tuple("Identify").field(identify).finish(),
            Self::Resume {
                session_id, seq, ..
            } => f
                .debug_struct("Resume")
                .field("token", &"<redacted>")
                .field("session_id", session_id)
                .field("seq", seq)
                .finish(),
        }
    }
}
