use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum AuthError {
    #[error("OS secret store error: {0}")]
    SecretStore(String),
    #[error("OS keyring '{label}' is locked; unlock your default keyring and retry")]
    KeyringLocked { label: String },
    #[error("OS keyring '{label}' is not persistent; OpenOutlook requires a persistent default keyring")]
    KeyringNotPersistent { label: String },
    #[error("OS secret store timed out after {seconds}s")]
    SecretStoreTimeout { seconds: u64 },
    #[error("secret payload integrity check failed for key '{key}'")]
    SecretCorrupt { key: String },
    #[error("OAuth authorization denied ({error}): {description}")]
    OAuthDenied { error: String, description: String },
    #[error("OAuth state mismatch (possible CSRF or stale browser callback)")]
    StateMismatch,
    #[error("OAuth loopback callback timed out after {seconds}s")]
    LoopbackTimeout { seconds: u64 },
    #[error("OAuth token exchange failed ({status}): {body}")]
    TokenExchange { status: u16, body: String },
    #[error("OAuth token refresh failed ({status}): {body}")]
    TokenRefresh { status: u16, body: String },
    #[error("account '{account_id}' is not signed in or has no refresh token")]
    NotSignedIn { account_id: String },
    #[error("invalid OAuth configuration: {0}")]
    InvalidConfig(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, AuthError>;
