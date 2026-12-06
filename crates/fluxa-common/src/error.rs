//! Shared error types across Fluxa crates.

use thiserror::Error;

#[derive(Debug, Error, Clone)]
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

impl FluxaError {
    pub fn is_certificate_error(&self) -> bool {
        match self {
            Self::Network(msg) => {
                let lower = msg.to_ascii_lowercase();
                lower.contains("invalidcertificate")
                    || lower.contains("unknownissuer")
                    || lower.contains("notvalidforname")
                    || lower.contains("certificate")
            }
            _ => false,
        }
    }

    pub fn is_non_retryable(&self) -> bool {
        match self {
            Self::LinkExpired { status, .. } if *status == 403 || *status == 410 => true,
            Self::HttpStatus { status, .. }
                if (400..=499).contains(status) && !matches!(*status, 408 | 429) =>
            {
                true
            }
            Self::RemoteFileChanged { .. } => true,
            Self::Cancelled => true,
            Self::InsufficientDiskSpace { .. } => true,
            Self::FileConflict { .. } => true,
            Self::SecurityViolation { .. } => true,
            Self::ChecksumMismatch { .. } => true,
            other if other.is_certificate_error() => true,
            _ => false,
        }
    }

    pub fn is_transient_network_error(&self) -> bool {
        if self.is_non_retryable() {
            return false;
        }
        match self {
            Self::Network(_) => true,
            Self::HttpStatus { status, .. } => matches!(*status, 429 | 500 | 502 | 503 | 504),
            Self::Io(msg) => {
                let lower = msg.to_ascii_lowercase();
                lower.contains("reset")
                    || lower.contains("refused")
                    || lower.contains("timeout")
                    || lower.contains("timed out")
                    || lower.contains("pipe")
                    || lower.contains("abort")
                    || lower.contains("closed")
                    || lower.contains("eof")
                    || lower.contains("host")
            }
            _ => false,
        }
    }
}
