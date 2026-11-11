//! Shared error types across Fluxa crates.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum FluxaError {
    #[error("Invalid URL: {0}")]
    InvalidUrl(String),

    #[error("Network error: {0}")]
    Network(String),

    #[error("HTTP status {status}: {message}")]
    HttpStatus { status: u16, message: String },

    #[error("Link expired (HTTP {status}) — refresh link from browser")]
    LinkExpired { status: u16, url: String },

    #[error("Remote file changed since last pause (expected {expected}, got {actual})")]
    RemoteFileChanged { expected: String, actual: String },

    #[error("Insufficient disk space: required {required} bytes, available {available} bytes")]
    InsufficientDiskSpace { required: u64, available: u64 },

    #[error("Checksum mismatch ({algo}): expected {expected}, computed {actual}")]
    ChecksumMismatch {
        algo: String,
        expected: String,
        actual: String,
    },

    #[error("File conflict at {path}")]
    FileConflict { path: String },

    #[error("Database error: {0}")]
    Database(String),

    #[error("I/O error: {0}")]
    Io(String),

    #[error("Protocol error: {0}")]
    Protocol(String),

    #[error("Security violation: {0}")]
    SecurityViolation(String),

    #[error("Cancelled")]
    Cancelled,

    #[error("Not found: {0}")]
    NotFound(String),
}

impl From<std::io::Error> for FluxaError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<std::io::Error> for Box<FluxaError> {
    fn from(err: std::io::Error) -> Self {
        Box::new(FluxaError::Io(err.to_string()))
    }
}

pub type FluxaResult<T> = Result<T, FluxaError>;
