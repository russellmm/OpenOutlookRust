use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum GmailError {
    #[error("Gmail API HTTP error {status}: {message}")]
    Api { status: u16, message: String },
    #[error("Gmail API rate limited (429) after {attempts} attempts")]
    RateLimited { attempts: u32 },
    #[error("encoded MIME message ({size} bytes) exceeds Gmail's {limit}-byte (25 MB) limit")]
    MessageTooLarge { size: usize, limit: usize },
    #[error("header value contains forbidden CR/LF control characters")]
    HeaderInjection,
    #[error("HTTP transport error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

pub type Result<T> = std::result::Result<T, GmailError>;
