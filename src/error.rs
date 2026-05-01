use std::fmt;

/// Unified error type for the wget binary.
///
/// Variants are added as new milestones require them.
#[derive(Debug)]
pub enum WgetError {
    /// Configuration / flag parsing error (invalid combination, bad value).
    ParseError(String),
    /// I/O error wrapping `std::io::Error`.
    Io(std::io::Error),
    /// Transport-level HTTP error (connect, TLS, timeout, body stream).
    Http(reqwest::Error),
    /// Final HTTP response had a non-success status.
    HttpStatus(u16, String),
}

impl fmt::Display for WgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WgetError::ParseError(msg) => write!(f, "{msg}"),
            WgetError::Io(e) => write!(f, "io error: {e}"),
            WgetError::Http(e) => write!(f, "http error: {e}"),
            WgetError::HttpStatus(code, reason) => write!(f, "status {code} {reason}"),
        }
    }
}

impl std::error::Error for WgetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            WgetError::ParseError(_) | WgetError::HttpStatus(_, _) => None,
            WgetError::Io(e) => Some(e),
            WgetError::Http(e) => Some(e),
        }
    }
}

impl From<std::io::Error> for WgetError {
    fn from(e: std::io::Error) -> Self {
        WgetError::Io(e)
    }
}

impl From<reqwest::Error> for WgetError {
    fn from(e: reqwest::Error) -> Self {
        WgetError::Http(e)
    }
}
