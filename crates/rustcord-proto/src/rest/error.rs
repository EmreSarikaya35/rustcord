use std::time::Duration;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum RestError {
    #[error("the token contains characters that cannot be sent in a header")]
    InvalidToken,
    #[error("the token was rejected")]
    Unauthorized,
    #[error("missing permission")]
    Forbidden,
    #[error("not found")]
    NotFound,
    /// Discord wants a captcha solved. This client does not attempt to; the
    /// action has to be done in the official client.
    #[error("a captcha is required to complete this action")]
    CaptchaRequired,
    #[error("rate limited; retry after {retry_after:?}")]
    RateLimited { retry_after: Duration },
    #[error("unexpected HTTP status {0}")]
    Http(u16),
    #[error("network error: {0}")]
    Network(String),
    #[error("unexpected response body: {0}")]
    Decode(String),
}

impl From<reqwest::Error> for RestError {
    fn from(error: reqwest::Error) -> Self {
        // The URL is dropped so that errors stay safe to log.
        let error = error.without_url();
        if error.is_decode() {
            RestError::Decode(error.to_string())
        } else {
            RestError::Network(error.to_string())
        }
    }
}
