use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Google Drive error {status}: {message}")]
    Drive { status: u16, message: String },
    #[error("network error: {0}")]
    Network(String),
    #[error("not signed in: {0}")]
    Auth(String),
    #[error("your Google sign-in expired. Sign in again")]
    SignInExpired,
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
        match self {
            Error::Network(_) | Error::Checksum(_) => true,
            Error::Drive { status, message } => {
                let m = message.to_lowercase();
                *status == 429 || *status >= 500 || (*status == 403 && m.contains("ratelimit"))
            }
            _ => false,
        }
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        Error::Network(e.to_string())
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
        assert!(Error::Drive { status: 503, message: "backendError".into() }.is_transient());
        assert!(Error::Drive { status: 429, message: String::new() }.is_transient());
        assert!(Error::Drive { status: 403, message: "User Rate Limit Exceeded (userRateLimitExceeded)".into() }.is_transient());
        assert!(Error::Checksum("x".into()).is_transient(), "a bad transfer is retried, never accepted");
        assert!(!Error::Drive { status: 403, message: "insufficientFilePermissions".into() }.is_transient());
        assert!(!Error::SignInExpired.is_transient());
    }
}
