use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("malformed gateway frame: {0}")]
    MalformedFrame(#[from] serde_json::Error),
    #[error("gateway frame is not a JSON object")]
    FrameNotAnObject,
}
