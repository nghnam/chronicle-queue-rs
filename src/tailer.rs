//! The tailer (spec §6).
//!
//! A tailer's cursor is (cycle, sequence): the excerpt the next read returns, in any direction.
//! Forward reads walk the file from a cached position; backward reads look each excerpt up
//! through the index (an O(1) lookup plus a scan of fewer than `index_spacing` excerpts).

use std::sync::Arc;

use crate::error::Result;
use crate::queue::Inner;
use crate::store::{DATA_START, Index, NamedPosition, Record, StoreFile};

/// Which way reads move (Java `TailerDirection`, T-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TailerDirection {
    /// Read without moving.
    None,
    /// Increasing indexes.
    #[default]
    Forward,
    /// Decreasing indexes.
    Backward,
}

/// What the tailer last found (Java `TailerState`, T-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailerState {
    /// Not positioned yet: nothing read or moved to, or the queue is empty.
    Uninitialised,
    /// Positioned in a cycle with a file (it may be waiting for the next excerpt there).
    FoundInCycle,
    /// At the end-of-file marker of the last cycle, with no later cycle yet.
    EndOfCycle,
    /// A seek asked for an excerpt its cycle has not reached.
    NotReachedInCycle,
    /// Reading backward went before the first excerpt.
    BeyondStartOfCycle,
    /// A seek asked for a cycle with no file.
    CycleNotFound,
}

/// Reads a queue's excerpts (Java `ExcerptTailer`). Tailers poll: a read that finds nothing
/// returns `None`, and the excerpt is returned once it is written (T-1).
pub struct Tailer {
    queue: Arc<Inner>,
    index: Index,
    store: Option<StoreFile>,
    /// The cycle file the tailer was in before `store`, kept open so moving back and forth between
    /// two cycles (seeks, direction changes) opens nothing.
    spare: Option<StoreFile>,
    /// The sequence of the excerpt the next read returns.
    seq: u64,
    /// The file position of `seq`, when known (forward reads keep it current).
    pos: Option<u64>,
    /// Backward reading went before sequence 0 of the current cycle.
    before_start: bool,
    direction: TailerDirection,
    state: TailerState,
    /// A named tailer's persisted position (T-7).
    named: Option<NamedPosition>,
}

/// The directory named tailers keep their positions in (T-7).
pub const TAILERS_DIR: &str = "tailers";

/// What reading the current excerpt does to the cursor.
#[derive(Clone, Copy)]
enum Step {
    Forward { next: u64 },
    Backward,
    Stay,
}

impl Tailer {
    pub(crate) fn new(queue: Arc<Inner>) -> Tailer {
        let index = Index::new(queue.roll_cycle);
        Tailer {
            queue,
            index,
            store: None,
            spare: None,
            seq: 0,
            pos: None,
            before_start: false,
            direction: TailerDirection::Forward,
            state: TailerState::Uninitialised,
            named: None,
        }
    }

    pub(crate) fn named(queue: Arc<Inner>, id: &str) -> Result<Tailer> {
        let position = NamedPosition::open(&queue.dir.join(TAILERS_DIR), id)?;
        let saved = position.load();
        let mut tailer = Tailer::new(queue);
        if let Some(index) = saved {
            tailer.resume_at(index)?;
        }
        tailer.named = Some(position);
        Ok(tailer)
    }

    /// Positions the cursor at `index` even when that excerpt is not written yet (a named
    /// tailer that had read everything); falls back to the start when its cycle is gone.
    fn resume_at(&mut self, index: u64) -> Result<()> {
        let rc = self.queue.roll_cycle;
        match self.queue.open_store(rc.to_cycle(index), false)? {
            Some(store) => self.enter(store, rc.to_sequence(index), None),
            None => self.to_start()?,
        }
        Ok(())
    }

    /// Sets the direction reads move in (T-4); the cursor does not move.
    pub fn direction(&mut self, direction: TailerDirection) -> &mut Self {
        self.direction = direction;
        self
    }

    pub fn get_direction(&self) -> TailerDirection {
        self.direction
    }

    /// What the tailer last found (T-6).
    pub fn state(&self) -> TailerState {
        self.state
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
        if self.direction == TailerDirection::Backward && self.store.is_some() {
            // Settle a cursor past the end or before the start onto the excerpt a backward
            // read returns next, so the index names it.
            let _ = self.peek_backward();
        }
        match &self.store {
            Some(s) => self.queue.roll_cycle.to_index(s.cycle(), self.seq),
            None => 0,
        }
    }

    /// The open file of `cycle`: the current or the spare one when it is that cycle, else opened.
    /// The caller passes it to `enter` or `put_back`.
    fn take_store(&mut self, cycle: u32) -> Result<Option<StoreFile>> {
        if self.store.as_ref().is_some_and(|s| s.cycle() == cycle) {
            return Ok(self.store.take());
        }
        if self.spare.as_ref().is_some_and(|s| s.cycle() == cycle) {
            return Ok(self.spare.take());
        }
        self.queue.open_store(cycle, false)
    }

    /// Returns a store `take_store` gave out without entering it.
    fn put_back(&mut self, store: StoreFile) {
        if self.store.is_none() {
            self.store = Some(store);
        } else {
            self.spare = Some(store);
        }
    }

    fn enter(&mut self, store: StoreFile, seq: u64, pos: Option<u64>) {
        if let Some(old) = self.store.take()
            && old.cycle() != store.cycle()
        {
            self.spare = Some(old);
        }
        self.store = Some(store);
        self.seq = seq;
        self.pos = pos;
        self.before_start = false;
        self.state = TailerState::FoundInCycle;
    }

    fn open_first(&mut self) -> Result<bool> {
        for cycle in self.queue.cycles()? {
            if let Some(store) = self.take_store(cycle)? {
                self.enter(store, 0, Some(DATA_START));
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Positions the tailer at `index` (T-3). False when that excerpt does not exist (yet);
    /// the tailer stays where it was and `state()` says why.
    pub fn move_to_index(&mut self, index: u64) -> Result<bool> {
        let rc = self.queue.roll_cycle;
        let (cycle, seq) = (rc.to_cycle(index), rc.to_sequence(index));
        let Some(mut store) = self.take_store(cycle)? else {
            self.state = TailerState::CycleNotFound;
            return Ok(false);
        };
        match self.index.find(&mut store, seq) {
            Ok(Some(pos)) => {
                self.enter(store, seq, Some(pos));
                Ok(true)
            }
            Ok(None) => {
                self.put_back(store);
                self.state = TailerState::NotReachedInCycle;
                Ok(false)
            }
            Err(e) => {
                self.put_back(store);
                Err(e)
            }
        }
    }

    /// Positions the tailer at the start of `cycle` (T-3). False when it has no file.
    pub fn move_to_cycle(&mut self, cycle: u32) -> Result<bool> {
        match self.take_store(cycle)? {
            Some(store) => {
                self.enter(store, 0, Some(DATA_START));
                Ok(true)
            }
            None => {
                self.state = TailerState::CycleNotFound;
                Ok(false)
            }
        }
    }

    /// Positions the tailer at the first excerpt (T-3).
    pub fn to_start(&mut self) -> Result<()> {
        if let Some(old) = self.store.take() {
            self.spare = Some(old);
        }
        self.state = TailerState::Uninitialised;
        self.open_first()?;
        Ok(())
    }

    /// Positions the tailer after the last excerpt, so the next forward read returns only
    /// excerpts written later; reading backward from there returns the last excerpt (T-3, T-4).
    pub fn to_end(&mut self) -> Result<()> {
        let Some(&last) = self.queue.cycles()?.last() else {
            self.store = None;
            self.state = TailerState::Uninitialised;
            return Ok(());
        };
        if let Some(mut store) = self.take_store(last)? {
            let (pos, count, _) = self.index.end(&mut store)?;
            self.enter(store, count, Some(pos));
        }
        Ok(())
    }

    /// The file position of the cursor, looked up when a backward read lost it.
    fn position(&mut self) -> Result<Option<u64>> {
        if let Some(pos) = self.pos {
            return Ok(Some(pos));
        }
        let store = self.store.as_mut().expect("positioned");
        let pos = match self.index.find(store, self.seq)? {
            Some(pos) => Some(pos),
            None => {
                let (end, count, _) = self.index.end(store)?;
                (self.seq >= count).then_some(end)
            }
        };
        self.pos = pos;
        Ok(pos)
    }

    /// The next excerpt forward: (position, length, next position), not consumed.
    fn peek_forward(&mut self) -> Result<Option<(u64, usize, u64)>> {
        if self.before_start {
            self.before_start = false;
            self.seq = 0;
            self.pos = Some(DATA_START);
        }
        let Some(mut pos) = self.position()? else {
            return Ok(None);
        };
        loop {
            let store = self.store.as_mut().expect("positioned");
            match store.read_at(pos)? {
                Record::Excerpt {
                    metadata: true,
                    next,
                    ..
                } => pos = next,
                Record::Excerpt { len, next, .. } => {
                    self.pos = Some(pos);
                    self.state = TailerState::FoundInCycle;
                    return Ok(Some((pos, len, next)));
                }
                Record::Empty | Record::NotComplete { .. } => {
                    self.pos = Some(pos);
                    self.state = TailerState::FoundInCycle;
                    return Ok(None);
                }
                Record::EndOfFile => {
                    self.pos = Some(pos);
                    if !self.next_cycle()? {
                        self.state = TailerState::EndOfCycle;
                        return Ok(None);
                    }
                    pos = DATA_START;
                }
            }
        }
    }

    fn next_cycle(&mut self) -> Result<bool> {
        let current = self.cycle().unwrap_or(0);
        for cycle in self.queue.cycles()? {
            if cycle > current
                && let Some(store) = self.take_store(cycle)?
            {
                self.enter(store, 0, Some(DATA_START));
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The excerpt at the cursor for a backward read: its position and length.
    fn peek_backward(&mut self) -> Result<Option<(u64, usize)>> {
        loop {
            if self.before_start {
                // Move to the last excerpt of the previous cycle with any.
                let current = self.cycle().unwrap_or(0);
                let mut found = false;
                for cycle in self.queue.cycles()?.into_iter().rev() {
                    if cycle >= current {
                        continue;
                    }
                    if let Some(mut store) = self.take_store(cycle)? {
                        let (_, count, _) = self.index.end(&mut store)?;
                        if count > 0 {
                            self.enter(store, count - 1, None);
                            found = true;
                            break;
                        }
                        self.put_back(store);
                    }
                }
                if !found {
                    self.state = TailerState::BeyondStartOfCycle;
                    return Ok(None);
                }
            }
            let store = self.store.as_mut().expect("positioned");
            if let Some(pos) = self.index.find(store, self.seq)? {
                let Record::Excerpt { len, .. } = store.read_at(pos)? else {
                    return Ok(None);
                };
                self.pos = Some(pos);
                self.state = TailerState::FoundInCycle;
                return Ok(Some((pos, len)));
            }
            // The cursor is past the end of its cycle (after `to_end`): step back to the last one.
            let (_, count, _) = self.index.end(store)?;
            if count == 0 {
                self.before_start = true;
                continue;
            }
            self.seq = count - 1;
            self.pos = None;
        }
    }

    /// The next excerpt in the tailer's direction, if one is available (T-1).
    pub fn reading_document(&mut self) -> Result<Option<ReadingDocument<'_>>> {
        if self.store.is_none() && !self.open_first()? {
            return Ok(None);
        }
        let found = match self.direction {
            TailerDirection::Backward => self
                .peek_backward()?
                .map(|(pos, len)| (pos, len, Step::Backward)),
            TailerDirection::Forward => self
                .peek_forward()?
                .map(|(pos, len, next)| (pos, len, Step::Forward { next })),
            TailerDirection::None => self
                .peek_forward()?
                .map(|(pos, len, _)| (pos, len, Step::Stay)),
        };
        let Some((pos, len, step)) = found else {
            return Ok(None);
        };
        let index = self.index();
        Ok(Some(ReadingDocument {
            tailer: self,
            pos,
            len,
            index,
            step: Some(step),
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

    fn advance(&mut self, step: Step) {
        match step {
            Step::Forward { next } => {
                self.seq += 1;
                self.pos = Some(next);
            }
            Step::Backward => {
                self.pos = None;
                if self.seq == 0 {
                    self.before_start = true;
                } else {
                    self.seq -= 1;
                }
            }
            Step::Stay => {}
        }
        if let (Some(named), Some(store)) = (&self.named, &self.store)
            && !self.before_start
        {
            named.save(self.queue.roll_cycle.to_index(store.cycle(), self.seq));
        }
    }
}

/// An excerpt being read. Dropping it consumes the excerpt; [`rollback`](Self::rollback)
/// leaves the tailer where it was (T-5).
pub struct ReadingDocument<'a> {
    tailer: &'a mut Tailer,
    pos: u64,
    len: usize,
    index: u64,
    step: Option<Step>,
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
        self.step = None;
    }
}

impl Drop for ReadingDocument<'_> {
    fn drop(&mut self) {
        if let Some(step) = self.step {
            self.tailer.advance(step);
        }
    }
}
