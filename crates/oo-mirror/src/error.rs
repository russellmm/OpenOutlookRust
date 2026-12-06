use thiserror::Error;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum MirrorError {
    #[error("PST error: {0}")]
    Pst(#[from] openpst_rs::Error),
    #[error("PST lock file '{path}' is held ({detail})")]
    Locked { path: String, detail: String },
    #[error("SQLite sync state error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("folder '{remote_id}' is not mapped in mirror")]
    FolderNotMapped { remote_id: String },
    #[error("invalid mirror argument: {0}")]
    InvalidArgument(String),
}

pub type Result<T> = std::result::Result<T, MirrorError>;
