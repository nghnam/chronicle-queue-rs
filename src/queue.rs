//! The queue (spec §2): a directory of cycle files plus `metadata.cqm`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::appender::Appender;
use crate::error::{Error, Result};
use crate::metadata::Metadata;
use crate::roll_cycle::RollCycle;
use crate::store::{Index, MIN_BLOCK_SIZE, StoreFile};
use crate::tailer::Tailer;
use crate::time::{SystemTimeProvider, TimeProvider};

/// The default growth step of a cycle file (Q-1).
pub const DEFAULT_BLOCK_SIZE: u64 = 64 << 20;

/// Builds or opens a queue (Q-1).
pub struct QueueBuilder {
    path: PathBuf,
    roll_cycle: Option<RollCycle>,
    epoch: Option<i64>,
    time: Arc<dyn TimeProvider>,
    block_size: u64,
    read_only: bool,
}

impl QueueBuilder {
    /// The roll cycle of a new queue (an existing queue keeps its own, Q-2).
    pub fn roll_cycle(mut self, rc: RollCycle) -> Self {
        self.roll_cycle = Some(rc);
        self
    }

    /// The epoch of a new queue, in milliseconds (default: the roll cycle's).
    pub fn epoch(mut self, epoch: i64) -> Self {
        self.epoch = Some(epoch);
        self
    }

    pub fn time_provider(mut self, time: Arc<dyn TimeProvider>) -> Self {
        self.time = time;
        self
    }

    /// How much a cycle file grows by at a time (minimum 64 KiB).
    pub fn block_size(mut self, bytes: u64) -> Self {
        self.block_size = bytes;
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn build(self) -> Result<ChronicleQueue> {
        if self.read_only {
            if !self.path.is_dir() {
                return Err(Error::InvalidArgument(format!(
                    "{} does not exist (a read-only queue is never created)",
                    self.path.display()
                )));
            }
        } else {
            fs::create_dir_all(&self.path)?;
        }
        let rc = self.roll_cycle.unwrap_or_default();
        let create = (!self.read_only).then(|| Metadata {
            roll_cycle: rc,
            epoch: self.epoch.unwrap_or(rc.default_epoch()),
        });
        let meta = Metadata::load_or_create(&self.path, create)?;
        Ok(ChronicleQueue {
            inner: Arc::new(Inner {
                dir: self.path,
                roll_cycle: meta.roll_cycle,
                epoch: meta.epoch,
                time: self.time,
                block_size: self.block_size.max(MIN_BLOCK_SIZE),
                read_only: self.read_only,
                write_lock: Mutex::new(Writer::default()),
                waiting: std::sync::atomic::AtomicUsize::new(0),
            }),
        })
    }
}

pub(crate) struct Inner {
    pub(crate) dir: PathBuf,
    pub(crate) roll_cycle: RollCycle,
    pub(crate) epoch: i64,
    pub(crate) time: Arc<dyn TimeProvider>,
    pub(crate) block_size: u64,
    pub(crate) read_only: bool,
    /// The writer every appender of this queue shares, behind this process's write mutex.
    pub(crate) write_lock: Mutex<Writer>,
    /// Threads of this process waiting for `write_lock`.
    pub(crate) waiting: std::sync::atomic::AtomicUsize,
}

/// State shared by every appender of one queue: the open `queue.lock` file and the cycle file
/// being written with where its data ends.
#[derive(Default)]
pub(crate) struct Writer {
    lock_file: Option<fs::File>,
    /// This process holds the `flock`: handed from one appender thread to the next while
    /// threads wait for the mutex, so a busy process pays two syscalls per batch, not per write.
    flock_held: bool,
    /// Consecutive hand-offs without releasing the `flock`; bounded so other processes get a turn.
    handoffs: u32,
    pub(crate) cursor: Option<crate::appender::Cursor>,
}

/// The file every appender of every process locks while writing (A-4).
pub const LOCK_FILE: &str = "queue.lock";

/// Held while an appender writes: this process's mutex plus an exclusive lock on `queue.lock`.
pub(crate) struct WriteGuard<'a> {
    guard: std::sync::MutexGuard<'a, Writer>,
    waiting: &'a std::sync::atomic::AtomicUsize,
}

/// How many times in a row a busy process may hand the `flock` between its threads.
const MAX_HANDOFFS: u32 = 64;

impl WriteGuard<'_> {
    pub(crate) fn writer(&mut self) -> &mut Writer {
        &mut self.guard
    }
}

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        let w = &mut *self.guard;
        let others = self.waiting.load(std::sync::atomic::Ordering::Acquire) > 0;
        if others && w.handoffs < MAX_HANDOFFS {
            w.handoffs += 1; // keep the flock for the thread that gets the mutex next
            return;
        }
        w.handoffs = 0;
        w.flock_held = false;
        if let Some(f) = w.lock_file.as_ref() {
            let _ = f.unlock();
        }
    }
}

impl Inner {
    /// Takes the write lock: other threads of this process, then other processes (A-4). A
    /// thread that panicked while holding it left nothing half-done that recovery (A-5) cannot
    /// handle, so a poisoned mutex is taken over.
    pub(crate) fn lock_for_write(&self) -> Result<WriteGuard<'_>> {
        use std::sync::atomic::Ordering;
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let guard = self.write_lock.lock();
        self.waiting.fetch_sub(1, Ordering::AcqRel);
        let mut guard = guard.unwrap_or_else(|p| p.into_inner());
        if guard.lock_file.is_none() {
            let f = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.dir.join(LOCK_FILE))?;
            guard.lock_file = Some(f);
        }
        if !guard.flock_held {
            guard.lock_file.as_ref().expect("opened above").lock()?;
            guard.flock_held = true;
        }
        Ok(WriteGuard {
            guard,
            waiting: &self.waiting,
        })
    }

    pub(crate) fn cycle_path(&self, cycle: u32) -> PathBuf {
        self.dir.join(self.roll_cycle.file_name(cycle, self.epoch))
    }

    pub(crate) fn current_cycle(&self) -> u32 {
        self.roll_cycle.current(self.time.as_ref(), self.epoch)
    }

    /// Every cycle with a file, ascending (Q-3).
    pub(crate) fn cycles(&self) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            if let Some(name) = entry.file_name().to_str()
                && let Some(c) = self.roll_cycle.parse_file_name(name, self.epoch)
            {
                out.push(c);
            }
        }
        out.sort_unstable();
        Ok(out)
    }

    pub(crate) fn open_store(&self, cycle: u32, writable: bool) -> Result<Option<StoreFile>> {
        match StoreFile::open(self.cycle_path(cycle), self.block_size, writable) {
            Ok(s) => Ok(Some(s)),
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// How many excerpts a cycle holds (I-3), found through the index.
    pub(crate) fn count(&self, store: &mut StoreFile) -> Result<u64> {
        Ok(Index::new(self.roll_cycle).end(store)?.1)
    }
}

/// A persisted queue in a directory (Java `SingleChronicleQueue`). Cheap to clone.
#[derive(Clone)]
pub struct ChronicleQueue {
    pub(crate) inner: Arc<Inner>,
}

impl ChronicleQueue {
    /// A builder for the queue in `path`.
    pub fn builder(path: impl AsRef<Path>) -> QueueBuilder {
        QueueBuilder {
            path: path.as_ref().to_path_buf(),
            roll_cycle: None,
            epoch: None,
            time: Arc::new(SystemTimeProvider),
            block_size: DEFAULT_BLOCK_SIZE,
            read_only: false,
        }
    }

    pub fn path(&self) -> &Path {
        &self.inner.dir
    }

    pub fn roll_cycle(&self) -> RollCycle {
        self.inner.roll_cycle
    }

    pub fn epoch(&self) -> i64 {
        self.inner.epoch
    }

    pub fn is_read_only(&self) -> bool {
        self.inner.read_only
    }

    /// An appender (A-1). Fails on a read-only queue.
    pub fn create_appender(&self) -> Result<Appender> {
        if self.inner.read_only {
            return Err(Error::InvalidArgument("the queue is read-only".into()));
        }
        Ok(Appender::new(self.inner.clone()))
    }

    /// A tailer starting at the first excerpt (T-2).
    pub fn create_tailer(&self) -> Result<Tailer> {
        Ok(Tailer::new(self.inner.clone()))
    }

    /// A tailer whose position persists under `id` in the queue directory (T-7): a new tailer
    /// with the same id, in this or another process, resumes after the last excerpt read.
    pub fn create_tailer_named(&self, id: &str) -> Result<Tailer> {
        Tailer::named(self.inner.clone(), id)
    }

    /// The lowest cycle with a file (Q-3).
    pub fn first_cycle(&self) -> Result<Option<u32>> {
        Ok(self.inner.cycles()?.first().copied())
    }

    /// The highest cycle with a file (Q-3).
    pub fn last_cycle(&self) -> Result<Option<u32>> {
        Ok(self.inner.cycles()?.last().copied())
    }

    /// The index of the first excerpt (Q-4).
    pub fn first_index(&self) -> Result<Option<u64>> {
        for cycle in self.inner.cycles()? {
            if let Some(mut store) = self.inner.open_store(cycle, false)?
                && self.inner.count(&mut store)? > 0
            {
                return Ok(Some(self.inner.roll_cycle.to_index(cycle, 0)));
            }
        }
        Ok(None)
    }

    /// The index of the last excerpt (Q-4).
    pub fn last_index(&self) -> Result<Option<u64>> {
        for cycle in self.inner.cycles()?.into_iter().rev() {
            if let Some(mut store) = self.inner.open_store(cycle, false)? {
                let n = self.inner.count(&mut store)?;
                if n > 0 {
                    return Ok(Some(self.inner.roll_cycle.to_index(cycle, n - 1)));
                }
            }
        }
        Ok(None)
    }

    /// How many excerpts `cycle` holds (I-3); 0 when it has no file.
    pub fn excerpts_in_cycle(&self, cycle: u32) -> Result<u64> {
        match self.inner.open_store(cycle, false)? {
            Some(mut store) => self.inner.count(&mut store),
            None => Ok(0),
        }
    }
}
