//! The crate's error type.

use std::fmt;
use std::io;

/// Everything a queue operation can fail with.
#[derive(Debug)]
pub enum Error {
    /// An I/O error from the file system.
    Io(io::Error),
    /// A caller passed something the spec does not allow.
    InvalidArgument(String),
    /// A file's contents do not follow the format (spec §3).
    Corrupt(String),
    /// A cycle holds `max_messages_per_cycle` excerpts already (spec A-6).
    CycleFull { cycle: u32, max: u64 },
}

/// `Result` with [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::InvalidArgument(m) => write!(f, "invalid argument: {m}"),
            Error::Corrupt(m) => write!(f, "corrupt queue file: {m}"),
            Error::CycleFull { cycle, max } => {
                write!(f, "cycle {cycle} is full: it already holds {max} excerpts")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
