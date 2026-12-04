use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum GraphError {
    #[error("Microsoft Graph HTTP error {status}: {message}")]
    Api { status: u16, message: String },
    #[error("Microsoft Graph rate limited (429) after {attempts} attempts")]
    RateLimited { attempts: u32 },
    #[error("permanent delete refused without explicit PermanentDeleteGuard::Confirmed")]
    PermanentDeleteRefused,
    #[error("HTTP transport error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid Graph URL or argument: {0}")]
    InvalidArgument(String),
}

pub type Result<T> = std::result::Result<T, GraphError>;
