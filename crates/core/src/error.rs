//! Typed errors. Every error carries a recovery action for the user.

use serde::Serialize;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, AppError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    InvalidTime,
    InvalidRange,
    InvalidRequest,
    UnsupportedCapability,
    NeedsInput,
    Network,
    HttpStatus,
    ByteRange,
    SourceChanged,
    Cancelled,
    Media,
    Storage,
    Filesystem,
    Encryption,
    LivePlaylist,
    Timeline,
    Internal,
}

/// An error with a stable code and a suggested recovery action.
#[derive(Debug, Clone, Error)]
#[error("{message}")]
pub struct AppError {
    pub kind: ErrorKind,
    pub code: &'static str,
    pub message: String,
    pub recovery: String,
    pub retryable: bool,
}

impl AppError {
    pub fn new(
        kind: ErrorKind,
        code: &'static str,
        message: impl Into<String>,
        recovery: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            code,
            message: message.into(),
            recovery: recovery.into(),
            retryable: false,
        }
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn invalid_time(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::InvalidTime,
            "invalid_time",
            message,
            "Use HH:MM:SS or HH:MM:SS.ffffff.",
        )
    }

    pub fn invalid_range_spec(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::InvalidRange,
            "invalid_range_spec",
            message,
            "Write a range as START-END, for example 01:00:00-02:00:00.",
        )
    }

    pub fn invalid_range(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::InvalidRange,
            "invalid_range",
            message,
            "Fix the range so that 0 <= start < end <= available duration.",
        )
    }

    pub fn duplicate_range_id(id: &str) -> Self {
        Self::new(
            ErrorKind::InvalidRange,
            "duplicate_range_id",
            format!("range id '{id}' is used more than once"),
            "Give each range a unique id.",
        )
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::InvalidRequest,
            "invalid_request",
            message,
            "Choose either full download or one or more ranges, not both.",
        )
    }

    pub fn capability_unsupported(capability: &str, recovery: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::UnsupportedCapability,
            "capability_unsupported",
            format!("capability '{capability}' is not supported for this source"),
            recovery,
        )
    }

    pub fn needs_input(message: impl Into<String>, recovery: impl Into<String>) -> Self {
        Self::new(ErrorKind::NeedsInput, "needs_input", message, recovery)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::Network,
            "network_error",
            message,
            "Check the network connection and retry. Signed links may need a new import.",
        )
        .retryable(true)
    }

    pub fn http_status(status: u16, context: &str) -> Self {
        let retryable = status == 429 || (500..600).contains(&status);
        let (code, recovery) = match status {
            401 | 403 => (
                "unauthorized",
                "Refresh authorization or import the file again. Do not share credentials.",
            ),
            404 | 410 => (
                "not_found",
                "The media is no longer available. Plan the source again.",
            ),
            429 => (
                "rate_limited",
                "Wait for the retry delay, then retry with fewer workers.",
            ),
            416 => (
                "range_not_satisfiable",
                "The source changed or the byte range is invalid. Plan the source again.",
            ),
            _ => (
                "http_error",
                "Retry. If the error persists, plan the source again.",
            ),
        };
        Self::new(
            ErrorKind::HttpStatus,
            code,
            format!("HTTP status {status} while fetching {context}"),
            recovery,
        )
        .retryable(retryable)
    }

    pub fn byte_range(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::ByteRange,
            "invalid_byte_range_response",
            message,
            "The server did not honor the Range request. Plan the source again or use a full resource.",
        )
    }

    pub fn source_changed(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::SourceChanged,
            "source_changed",
            message,
            "Start a fresh plan for the new source version.",
        )
    }

    pub fn cancelled() -> Self {
        Self::new(
            ErrorKind::Cancelled,
            "cancelled",
            "the job was cancelled",
            "Run download or resume to continue later.",
        )
    }

    pub fn media(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::Media,
            "media_error",
            message,
            "Check that FFmpeg and FFprobe are installed and that the source media is decodable.",
        )
    }

    pub fn storage(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::Storage,
            "storage_error",
            message,
            "Check free disk space and permissions for the destination folder.",
        )
    }

    pub fn filesystem(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::Filesystem,
            "filesystem_error",
            message,
            "Choose a writable destination folder with enough free space.",
        )
    }

    pub fn encryption() -> Self {
        Self::new(
            ErrorKind::Encryption,
            "encrypted_source",
            "the playlist uses encrypted media",
            "Encrypted sources are outside v1. Use an authorized unencrypted export.",
        )
    }

    pub fn live_playlist() -> Self {
        Self::new(
            ErrorKind::LivePlaylist,
            "live_playlist",
            "the playlist is not complete (EXT-X-ENDLIST is missing)",
            "Wait until the recording finishes, or use a completed playlist.",
        )
    }

    pub fn timeline(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::Timeline,
            "timeline_error",
            message,
            "Check the playlist for gaps or incompatible transitions, then plan again.",
        )
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            ErrorKind::Internal,
            "internal_error",
            message,
            "Run the command again. Report the issue with the redacted log.",
        )
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": self.kind,
            "code": self.code,
            "message": self.message,
            "recovery": self.recovery,
            "retryable": self.retryable,
        })
    }
}
