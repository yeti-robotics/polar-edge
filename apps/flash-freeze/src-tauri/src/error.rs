use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network error: {0}")]
    Network(String),
    /// The robot could not be reached or refused us. The text is written for people.
    #[error("{0}")]
    Robot(String),
    #[error("checksum mismatch: {0}")]
    Checksum(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("not allowed: {0}")]
    NotAllowed(String),
    #[error("not configured: {0}")]
    Config(String),
    #[error("stopped: {0}")]
    Cancelled(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Db(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl Error {
    /// Errors worth retrying with backoff (rate limits, server hiccups, network, a
    /// corrupted transfer). Everything else needs a person to look at it.
    pub fn is_transient(&self) -> bool {
        matches!(self, Error::Network(_) | Error::Io(_) | Error::Checksum(_))
    }
}

// Tauri commands return errors to the UI as plain strings.
impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_transient_errors() {
        assert!(Error::Network("reset".into()).is_transient());
        assert!(Error::Checksum("x".into()).is_transient(), "a bad transfer is retried, never accepted");
    }
}
