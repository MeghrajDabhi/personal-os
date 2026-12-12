use std::fmt;

/// Every failure that can occur while validating or applying a Personal OS
/// change. Variants are explicit so the broker can map them to API error codes
/// without string matching.
#[derive(Debug)]
pub enum Error {
    /// Malformed input (manifest, path, request).
    Invalid(String),
    /// A referenced object does not exist.
    NotFound(String),
    /// The caller is not authorised, or a confirmation token is missing.
    Denied(String),
    /// The requested state conflicts with the current state.
    Conflict(String),
    /// The operation is understood but not supported by this build.
    Unsupported(String),
    /// Cryptographic verification failed.
    Signature(String),
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Invalid(m) => write!(f, "invalid input: {m}"),
            Error::NotFound(m) => write!(f, "not found: {m}"),
            Error::Denied(m) => write!(f, "denied: {m}"),
            Error::Conflict(m) => write!(f, "conflict: {m}"),
            Error::Unsupported(m) => write!(f, "unsupported: {m}"),
            Error::Signature(m) => write!(f, "signature verification failed: {m}"),
            Error::Io(e) => write!(f, "i/o error: {e}"),
            Error::Json(e) => write!(f, "json error: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
