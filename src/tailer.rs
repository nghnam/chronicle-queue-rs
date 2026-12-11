//! The tailer (spec §6).

use std::sync::Arc;

use crate::error::Result;
use crate::queue::Inner;
use crate::store::{DATA_START, Record, StoreFile};

/// Reads a queue's excerpts (Java `ExcerptTailer`). Tailers poll: a read that finds nothing
/// returns `None`, and the excerpt is returned once it is written (T-1).
pub struct Tailer {
    queue: Arc<Inner>,
    store: Option<StoreFile>,
    pos: u64,
    seq: u64,
}

impl Tailer {
    pub(crate) fn new(queue: Arc<Inner>) -> Tailer {
        Tailer {
            queue,
            store: None,
            pos: DATA_START,
            seq: 0,
        }
    }

    /// The cycle the tailer is in, once it has found one.
    pub fn cycle(&self) -> Option<u32> {
        self.store.as_ref().map(|s| s.cycle())
    }

    /// The index of the excerpt the next read returns (T-2).
    pub fn index(&mut self) -> u64 {
        if self.store.is_none() {
            let _ = self.open_first();
        }
        match &self.store {
            Some(s) => self.queue.roll_cycle.to_index(s.cycle(), self.seq),
            None => 0,
        }
    }

    fn open_first(&mut self) -> Result<bool> {
        for cycle in self.queue.cycles()? {
            if let Some(store) = self.queue.open_store(cycle, false)? {
                self.store = Some(store);
                self.pos = DATA_START;
                self.seq = 0;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Moves to the next cycle with a file after the current one.
    fn next_cycle(&mut self) -> Result<bool> {
        let current = self.cycle().unwrap_or(0);
        for cycle in self.queue.cycles()? {
            if cycle > current
                && let Some(store) = self.queue.open_store(cycle, false)?
            {
                self.store = Some(store);
                self.pos = DATA_START;
                self.seq = 0;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Finds the next excerpt; returns (position, length, next position) without consuming it.
    fn peek(&mut self) -> Result<Option<(u64, usize, u64)>> {
        if self.store.is_none() && !self.open_first()? {
            return Ok(None);
        }
        loop {
            let store = self.store.as_mut().expect("opened above");
            match store.read_at(self.pos)? {
                Record::Excerpt {
                    metadata: true,
                    next,
                    ..
                } => self.pos = next,
                Record::Excerpt { len, next, .. } => return Ok(Some((self.pos, len, next))),
                Record::Empty | Record::NotComplete { .. } => return Ok(None),
                Record::EndOfFile => {
                    if !self.next_cycle()? {
                        return Ok(None);
                    }
                }
            }
        }
    }

    /// The next excerpt, if one is available (T-1).
    pub fn reading_document(&mut self) -> Result<Option<ReadingDocument<'_>>> {
        let Some((pos, len, next)) = self.peek()? else {
            return Ok(None);
        };
        let index = self.index();
        Ok(Some(ReadingDocument {
            tailer: self,
            pos,
            len,
            next,
            index,
            consume: true,
        }))
    }

    /// The next excerpt's bytes.
    pub fn read_bytes(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.reading_document()?.map(|d| d.bytes().to_vec()))
    }

    /// The next excerpt as text (invalid UTF-8 is replaced).
    pub fn read_text(&mut self) -> Result<Option<String>> {
        Ok(self
            .reading_document()?
            .map(|d| String::from_utf8_lossy(d.bytes()).into_owned()))
    }
}

/// An excerpt being read. Dropping it consumes the excerpt; [`rollback`](Self::rollback)
/// leaves the tailer where it was (T-5).
pub struct ReadingDocument<'a> {
    tailer: &'a mut Tailer,
    pos: u64,
    len: usize,
    next: u64,
    index: u64,
    consume: bool,
}

impl ReadingDocument<'_> {
    pub fn bytes(&self) -> &[u8] {
        let store = self.tailer.store.as_ref().expect("a document has a store");
        store.payload(self.pos, self.len)
    }

    pub fn index(&self) -> u64 {
        self.index
    }

    /// Leaves the excerpt unread.
    pub fn rollback(mut self) {
        self.consume = false;
    }
}

impl Drop for ReadingDocument<'_> {
    fn drop(&mut self) {
        if self.consume {
            self.tailer.pos = self.next;
            self.tailer.seq += 1;
        }
    }
}
