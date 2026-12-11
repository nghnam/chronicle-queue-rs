//! The tiered index of one cycle (spec §5, Java `SCQIndexing`).
//!
//! The primary array (its position is in the file header) has `index_count` slots; slot `k` holds
//! the position of secondary array `k`. Secondary slot `j` holds the position of the excerpt
//! with sequence `(k * index_count + j) * index_spacing`. Arrays are metadata excerpts whose
//! payload is `index_count` u64 slots, 8-byte aligned. Zero means "not indexed (yet)": a lookup
//! then falls back to the nearest earlier indexed excerpt, so a writer that died between
//! publishing an excerpt and indexing it costs a longer scan, never a wrong answer.

use crate::error::{Error, Result};
use crate::roll_cycle::RollCycle;
use crate::store::{DATA_START, Record, StoreFile};

use std::sync::atomic::Ordering;

/// The index geometry of a roll cycle.
#[derive(Debug, Clone, Copy)]
pub struct Index {
    count: u64,
    spacing: u64,
    max: u64,
}

impl Index {
    pub fn new(rc: RollCycle) -> Index {
        Index {
            count: rc.index_count() as u64,
            spacing: rc.index_spacing() as u64,
            max: rc.max_messages_per_cycle(),
        }
    }

    /// Payload bytes of one array: the slots plus room to align them to 8 bytes.
    fn array_len(&self) -> usize {
        self.count as usize * 8 + 4
    }

    fn slot_at(array: u64, i: u64) -> u64 {
        ((array + 4 + 7) & !7) + i * 8
    }

    fn load(store: &mut StoreFile, array: u64, i: u64) -> Result<u64> {
        Ok(store
            .slot(Index::slot_at(array, i))?
            .load(Ordering::Acquire))
    }

    fn store_slot(store: &mut StoreFile, array: u64, i: u64, value: u64) -> Result<()> {
        store
            .slot(Index::slot_at(array, i))?
            .store(value, Ordering::Release);
        Ok(())
    }

    fn write_array(&self, store: &mut StoreFile, pos: u64) -> Result<u64> {
        let zeros = vec![0u8; self.array_len()];
        store.append(pos, &zeros, true)
    }

    /// Appends the excerpt with sequence `seq` at `pos`, indexing it when it falls on the
    /// spacing (creating index arrays as needed, before the excerpt). Returns (position of the
    /// excerpt, position after it). Fails with [`Error::CycleFull`] past the cycle's capacity (A-6).
    pub fn append(
        &self,
        store: &mut StoreFile,
        mut pos: u64,
        seq: u64,
        payload: &[u8],
    ) -> Result<(u64, u64)> {
        if seq >= self.max {
            return Err(Error::CycleFull {
                cycle: store.cycle(),
                max: self.max,
            });
        }
        if !seq.is_multiple_of(self.spacing) {
            let next = store.append(pos, payload, false)?;
            return Ok((pos, next));
        }
        let entry = seq / self.spacing;
        let (k, j) = (entry / self.count, entry % self.count);
        let mut primary = store.index_position();
        if primary == 0 {
            let next = self.write_array(store, pos)?;
            primary = store.set_index_position(pos)?;
            pos = next;
        }
        let mut secondary = Index::load(store, primary, k)?;
        if secondary == 0 {
            let next = self.write_array(store, pos)?;
            Index::store_slot(store, primary, k, pos)?;
            secondary = pos;
            pos = next;
        }
        let at = pos;
        let next = store.append(pos, payload, false)?;
        Index::store_slot(store, secondary, j, at)?;
        Ok((at, next))
    }

    /// The nearest indexed excerpt at or before `seq`: (position, its sequence).
    fn nearest(&self, store: &mut StoreFile, seq: u64) -> Result<(u64, u64)> {
        let primary = store.index_position();
        if primary == 0 {
            return Ok((DATA_START, 0));
        }
        let entry = (seq / self.spacing).min(self.count * self.count - 1);
        let (mut k, mut j) = (entry / self.count, entry % self.count);
        loop {
            let secondary = Index::load(store, primary, k)?;
            if secondary != 0 {
                loop {
                    let p = Index::load(store, secondary, j)?;
                    if p != 0 {
                        return Ok((p, (k * self.count + j) * self.spacing));
                    }
                    if j == 0 {
                        break;
                    }
                    j -= 1;
                }
            }
            if k == 0 {
                return Ok((DATA_START, 0));
            }
            k -= 1;
            j = self.count - 1;
        }
    }

    /// The position of the excerpt with sequence `seq`, if it has been published.
    pub fn find(&self, store: &mut StoreFile, seq: u64) -> Result<Option<u64>> {
        if seq >= self.max {
            return Ok(None);
        }
        let (mut pos, mut at) = self.nearest(store, seq)?;
        loop {
            match store.read_at(pos)? {
                Record::Excerpt {
                    metadata: true,
                    next,
                    ..
                } => pos = next,
                Record::Excerpt { next, .. } => {
                    if at == seq {
                        return Ok(Some(pos));
                    }
                    at += 1;
                    pos = next;
                }
                _ => return Ok(None),
            }
        }
    }

    /// Whether `(pos, seq)` names a real boundary: `seq` excerpts lie before `pos`, and `pos` is the
    /// start of a record (metadata, an excerpt, the end of file or nothing yet), not the middle of one.
    pub fn is_boundary(&self, store: &mut StoreFile, pos: u64, seq: u64) -> Result<bool> {
        if pos < DATA_START || !pos.is_multiple_of(4) {
            return Ok(false);
        }
        let start = if seq == 0 {
            DATA_START
        } else {
            let Some(prev) = self.find(store, seq - 1)? else {
                return Ok(false);
            };
            match store.read_at(prev)? {
                Record::Excerpt { next, .. } => next,
                _ => return Ok(false),
            }
        };
        // Between the previous excerpt and the next one there may only be metadata (index arrays).
        let mut at = start;
        loop {
            if at == pos {
                return Ok(true);
            }
            if at > pos {
                return Ok(false);
            }
            match store.read_at(at)? {
                Record::Excerpt {
                    metadata: true,
                    next,
                    ..
                } => at = next,
                _ => return Ok(false),
            }
        }
    }

    /// Where the cycle's data ends: (position of the first unwritten header, excerpts before it).
    pub fn end(&self, store: &mut StoreFile) -> Result<(u64, u64, Record)> {
        let (mut pos, mut seq) = self.nearest(store, self.max.saturating_sub(1))?;
        loop {
            match store.read_at(pos)? {
                Record::Excerpt {
                    metadata: true,
                    next,
                    ..
                } => pos = next,
                Record::Excerpt { next, .. } => {
                    // `nearest` returns the indexed excerpt itself: passing it counts it.
                    seq += 1;
                    pos = next;
                }
                other => return Ok((pos, seq, other)),
            }
        }
    }
}
