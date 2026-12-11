//! The appender (spec §4).
//!
//! Appenders of one queue (and its clones) share one writer: the write lock, the open cycle file
//! and where its data ends. An appender therefore never re-walks excerpts another appender of the
//! same process wrote. Appenders in other processes are found through the store's write hint.

use std::io;
use std::sync::Arc;

use crate::error::{Error, Result};
use crate::queue::{Inner, Writer};
use crate::store::{Index, Record, StoreFile};

/// Where the shared writer's cycle file ends: the next write position and sequence number.
pub(crate) struct Cursor {
    store: StoreFile,
    pos: u64,
    seq: u64,
}

/// Appends excerpts to a queue (Java `ExcerptAppender`).
pub struct Appender {
    queue: Arc<Inner>,
    last_index: Option<u64>,
    last_cycle: Option<u32>,
    buffer: Vec<u8>,
}

impl Appender {
    pub(crate) fn new(queue: Arc<Inner>) -> Appender {
        Appender {
            queue,
            last_index: None,
            last_cycle: None,
            buffer: Vec::new(),
        }
    }

    /// The index of the last excerpt this appender wrote (A-1).
    pub fn last_index_appended(&self) -> Option<u64> {
        self.last_index
    }

    /// The cycle of this appender's last write.
    pub fn cycle(&self) -> Option<u32> {
        self.last_cycle
    }

    /// Appends `payload` as one excerpt and returns its index (A-1).
    pub fn write_bytes(&mut self, payload: &[u8]) -> Result<u64> {
        if payload.is_empty() {
            return Err(Error::InvalidArgument(
                "an empty excerpt is not stored (S-2)".into(),
            ));
        }
        let queue = self.queue.clone();
        let mut guard = queue.lock_for_write()?;
        let writer = guard.writer();
        let mut cycle = queue.current_cycle();
        loop {
            roll_to(&queue, writer, cycle)?;
            let cursor = writer.cursor.as_mut().expect("roll_to opened the cycle");
            if !catch_up(&queue, cursor)? {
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
        let cursor = writer.cursor.as_mut().expect("roll_to opened the cycle");
        let (_, next) =
            Index::new(rc).append(&mut cursor.store, cursor.pos, cursor.seq, payload)?;
        let index = rc.to_index(cursor.store.cycle(), cursor.seq);
        cursor.pos = next;
        cursor.seq += 1;
        cursor.store.set_write_hint(cursor.pos, cursor.seq)?;
        self.last_index = Some(index);
        self.last_cycle = Some(cursor.store.cycle());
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
}

/// The shared writer's position in `store`: its write hint when the hint names a real boundary,
/// else found through the index.
fn locate(queue: &Inner, store: &mut StoreFile) -> Result<(u64, u64)> {
    let index = Index::new(queue.roll_cycle);
    let (pos, seq) = store.write_hint();
    if index.is_boundary(store, pos, seq)? {
        return Ok((pos, seq));
    }
    let (pos, seq, _) = index.end(store)?;
    Ok((pos, seq))
}

/// Opens (or creates) the file of `cycle` for the shared writer, closing the previous cycle (A-3).
fn roll_to(queue: &Inner, writer: &mut Writer, cycle: u32) -> Result<()> {
    if let Some(c) = &writer.cursor
        && c.store.cycle() >= cycle
    {
        return Ok(());
    }
    // Close the latest earlier cycle, whoever wrote it, so tailers move on (S-4).
    if let Some(&prev) = queue.cycles()?.iter().rev().find(|&&c| c < cycle)
        && let Some(mut old) = queue.open_store(prev, true)?
    {
        let (mut end, seq) = locate(queue, &mut old)?;
        let mut cursor = Cursor {
            store: old,
            pos: end,
            seq,
        };
        if !catch_up(queue, &mut cursor)? {
            end = cursor.pos;
            cursor.store.write_end_of_file(end)?;
            cursor.store.set_write_hint(end, cursor.seq)?;
        }
    }
    let path = queue.cycle_path(cycle);
    let mut store = match StoreFile::create(&path, cycle, queue.block_size) {
        Ok(s) => s,
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::AlreadyExists => {
            StoreFile::open(&path, queue.block_size, true)?
        }
        Err(e) => return Err(e),
    };
    let (pos, seq) = locate(queue, &mut store)?;
    writer.cursor = Some(Cursor { store, pos, seq });
    Ok(())
}

/// Moves the cursor past excerpts other processes wrote since it last looked, jumping to the
/// store's write hint when it is ahead and valid. Returns true when the cycle is closed (an
/// end-of-file marker). Must hold the write lock: an incomplete excerpt found then belongs to a
/// writer that died, and is discarded (A-5).
fn catch_up(queue: &Inner, cursor: &mut Cursor) -> Result<bool> {
    let (hint_pos, hint_seq) = cursor.store.write_hint();
    if hint_pos > cursor.pos
        && hint_seq >= cursor.seq
        && Index::new(queue.roll_cycle).is_boundary(&mut cursor.store, hint_pos, hint_seq)?
    {
        cursor.pos = hint_pos;
        cursor.seq = hint_seq;
    }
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
                cursor.store.set_write_hint(cursor.pos, cursor.seq)?;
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
