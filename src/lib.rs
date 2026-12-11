//! chronicle_queue: Chronicle Queue's semantics in Rust. See `docs/spec/queue.md`.

mod error;
mod roll_cycle;
mod time;

pub use error::{Error, Result};
pub use roll_cycle::{FILE_SUFFIX, MAX_INDEX_COUNT, RollCycle, SUNDAY_00_00};
pub use time::{SetTimeProvider, SystemTimeProvider, TimeProvider};

pub mod store;
