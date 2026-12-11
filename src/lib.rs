//! chronicle_queue: Chronicle Queue's semantics in Rust. See `docs/spec/queue.md`.

mod appender;
mod error;
mod metadata;
mod queue;
mod roll_cycle;
mod tailer;
mod time;

pub mod store;

pub use appender::{Appender, WritingDocument};
pub use error::{Error, Result};
pub use queue::{ChronicleQueue, DEFAULT_BLOCK_SIZE, LOCK_FILE, QueueBuilder};
pub use roll_cycle::{FILE_SUFFIX, MAX_INDEX_COUNT, RollCycle, SUNDAY_00_00};
pub use tailer::{ReadingDocument, TAILERS_DIR, Tailer, TailerDirection, TailerState};
pub use time::{SetTimeProvider, SystemTimeProvider, TimeProvider};
