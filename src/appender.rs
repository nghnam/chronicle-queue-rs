//! The appender (spec §4).

use std::io;
use std::sync::Arc;

use crate::error::{Error, Result};
use crate::queue::Inner;
use crate::store::{DATA_START, Index, Record, StoreFile};

/// Where this appender's cycle file ends: the next write position and sequence number.
struct Cursor {
    store: StoreFile,
    pos: u64,
    seq: u64,
}

/// Appends excerpts to a queue (Java `ExcerptAppender`).
pub struct Appender {
    queue: Arc<Inner>,
    cursor: Option<Cursor>,
    last_index: Option<u64>,
    buffer: Vec<u8>,
}

impl Appender {
    pub(crate) fn new(queue: Arc<Inner>) -> Appender {
        Appender {
            queue,
            cursor: None,
            last_index: None,
            buffer: Vec::new(),
        }
    }

    /// The index of the last excerpt this appender wrote (A-1).
    pub fn last_index_appended(&self) -> Option<u64> {
        self.last_index
    }

    /// The cycle of the last write.
    pub fn cycle(&self) -> Option<u32> {
        self.cursor.as_ref().map(|c| c.store.cycle())
    }

    /// Appends `payload` as one excerpt and returns its index (A-1).
    pub fn write_bytes(&mut self, payload: &[u8]) -> Result<u64> {
        if payload.is_empty() {
            return Err(Error::InvalidArgument(
                "an empty excerpt is not stored (S-2)".into(),
            ));
        }
        let queue = self.queue.clone();
        let _guard = queue.lock_for_write()?;
        let mut cycle = queue.current_cycle();
        loop {
            self.roll_to(cycle)?;
            let cursor = self.cursor.as_mut().expect("roll_to opened the cycle");
            if !catch_up(cursor)? {
                break;
            }
            // Another appender closed this cycle (its clock is ahead): follow it to the latest.
            let closed = cursor.store.cycle();
            cycle = queue
                .cycles()?
                .last()
                .copied()
                .filter(|&c| c > closed)
                .unwrap_or(closed + 1);
        }
        let rc = queue.roll_cycle;
        let cursor = self.cursor.as_mut().expect("roll_to opened the cycle");
        let (_, next) =
            Index::new(rc).append(&mut cursor.store, cursor.pos, cursor.seq, payload)?;
        cursor.pos = next;
        let index = rc.to_index(cursor.store.cycle(), cursor.seq);
        cursor.seq += 1;
        self.last_index = Some(index);
        Ok(index)
    }

    /// Appends UTF-8 text as one excerpt.
    pub fn write_text(&mut self, text: &str) -> Result<u64> {
        self.write_bytes(text.as_bytes())
    }

    /// A document to write in several pieces, published on commit (A-2).
    pub fn writing_document(&mut self) -> Result<WritingDocument<'_>> {
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.clear();
        Ok(WritingDocument {
            appender: self,
            buffer,
            done: false,
        })
    }

    /// Opens (or creates) the file of `cycle`, closing the previous cycle (A-3).
    fn roll_to(&mut self, cycle: u32) -> Result<()> {
        if let Some(c) = &self.cursor
            && c.store.cycle() >= cycle
        {
            return Ok(());
        }
        let queue = &self.queue;
        // Close the latest earlier cycle, whoever wrote it, so tailers move on (S-4).
        if let Some(&prev) = queue.cycles()?.iter().rev().find(|&&c| c < cycle)
            && let Some(mut old) = queue.open_store(prev, true)?
        {
            let (end, record) = old.scan_from(DATA_START)?;
            if record == Record::Empty {
                old.write_end_of_file(end)?;
            }
        }
        let path = queue.cycle_path(cycle);
        let store = match StoreFile::create(&path, cycle, queue.block_size) {
            Ok(s) => s,
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::AlreadyExists => {
                StoreFile::open(&path, queue.block_size, true)?
            }
            Err(e) => return Err(e),
        };
        let mut store = store;
        let (pos, seq, _) = Index::new(queue.roll_cycle).end(&mut store)?;
        self.cursor = Some(Cursor { store, pos, seq });
        Ok(())
    }
}

/// Moves the cursor past excerpts other appenders wrote since it last looked. Returns true
/// when the cycle is closed (an end-of-file marker). Must hold the write lock: an incomplete
/// excerpt found then belongs to a writer that died, and is discarded (A-5).
fn catch_up(cursor: &mut Cursor) -> Result<bool> {
    loop {
        match cursor.store.read_at(cursor.pos)? {
            Record::Excerpt { metadata, next, .. } => {
                if !metadata {
                    cursor.seq += 1;
                }
                cursor.pos = next;
            }
            Record::Empty => return Ok(false),
            Record::EndOfFile => return Ok(true),
            Record::NotComplete { .. } => {
                cursor.pos = cursor.store.discard_incomplete(cursor.pos)?;
            }
        }
    }
}

/// A document being written (A-2): nothing is visible until [`commit`](Self::commit);
/// dropping it or calling [`rollback`](Self::rollback) discards it.
pub struct WritingDocument<'a> {
    appender: &'a mut Appender,
    buffer: Vec<u8>,
    done: bool,
}

impl WritingDocument<'_> {
    /// Publishes the document; `None` when nothing was written (an empty excerpt is not stored).
    pub fn commit(mut self) -> Result<Option<u64>> {
        self.done = true;
        let buffer = std::mem::take(&mut self.buffer);
        let result = if buffer.is_empty() {
            Ok(None)
        } else {
            self.appender.write_bytes(&buffer).map(Some)
        };
        self.appender.buffer = buffer;
        result
    }

    /// Discards the document.
    pub fn rollback(mut self) {
        self.done = true;
    }

    /// Bytes written so far.
    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }
}

impl io::Write for WritingDocument<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for WritingDocument<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.appender.buffer = std::mem::take(&mut self.buffer);
        }
    }
}
