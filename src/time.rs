//! Time providers (spec RC-1): where a queue reads "now" from.

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A source of wall-clock time in milliseconds since the Unix epoch.
pub trait TimeProvider: Send + Sync {
    /// Milliseconds since 1970-01-01T00:00:00Z.
    fn current_time_millis(&self) -> i64;
}

/// The system clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemTimeProvider;

impl TimeProvider for SystemTimeProvider {
    fn current_time_millis(&self) -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_millis() as i64,
            Err(e) => -(e.duration().as_millis() as i64),
        }
    }
}

/// A clock tests set by hand (Java `SetTimeProvider`).
#[derive(Debug, Default)]
pub struct SetTimeProvider {
    millis: AtomicI64,
}

impl SetTimeProvider {
    /// A clock reading `millis`.
    pub fn new(millis: i64) -> Self {
        SetTimeProvider {
            millis: AtomicI64::new(millis),
        }
    }

    /// Sets the time.
    pub fn set(&self, millis: i64) {
        self.millis.store(millis, Ordering::SeqCst);
    }

    /// Moves the time forward by `millis`.
    pub fn advance(&self, millis: i64) {
        self.millis.fetch_add(millis, Ordering::SeqCst);
    }
}

impl TimeProvider for SetTimeProvider {
    fn current_time_millis(&self) -> i64 {
        self.millis.load(Ordering::SeqCst)
    }
}

impl<T: TimeProvider + ?Sized> TimeProvider for std::sync::Arc<T> {
    fn current_time_millis(&self) -> i64 {
        (**self).current_time_millis()
    }
}
