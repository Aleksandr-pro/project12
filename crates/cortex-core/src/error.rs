use std::fmt;

/// Error type used across all cortex crates.
#[derive(Debug)]
pub enum Error {
    Io(String),
    Json(String),
    NotFound(String),
    Invalid(String),
    Config(String),
    Model(String),
    Ingest(String),
    Verify(String),
    External(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(m) => write!(f, "io: {}", m),
            Error::Json(m) => write!(f, "json: {}", m),
            Error::NotFound(m) => write!(f, "not found: {}", m),
            Error::Invalid(m) => write!(f, "invalid: {}", m),
            Error::Config(m) => write!(f, "config: {}", m),
            Error::Model(m) => write!(f, "model: {}", m),
            Error::Ingest(m) => write!(f, "ingest: {}", m),
            Error::Verify(m) => write!(f, "verify: {}", m),
            Error::External(m) => write!(f, "external: {}", m),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

impl From<std::str::Utf8Error> for Error {
    fn from(e: std::str::Utf8Error) -> Self {
        Error::Invalid(e.to_string())
    }
}

impl From<std::num::ParseIntError> for Error {
    fn from(e: std::num::ParseIntError) -> Self {
        Error::Invalid(e.to_string())
    }
}

impl From<std::num::ParseFloatError> for Error {
    fn from(e: std::num::ParseFloatError) -> Self {
        Error::Invalid(e.to_string())
    }
}
