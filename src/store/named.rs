//! A named tailer's persisted position (spec T-7): one 8-byte slot in a small mapped file,
//! `tailers/<id>.pos`, shared by every tailer with that id in any process.

use std::fs::OpenOptions;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use memmap2::{MmapMut, MmapOptions};

use crate::error::{Error, Result};

const SIZE: u64 = 64;

/// The position slot of one named tailer.
pub struct NamedPosition {
    map: MmapMut,
}

impl NamedPosition {
    /// Checks that `id` is a plain name: ASCII letters, digits, `.`, `_` and `-`, not starting
    /// with `.` (no path separators, nothing hidden).
    pub fn validate(id: &str) -> Result<()> {
        let ok = !id.is_empty()
            && !id.starts_with('.')
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if ok {
            Ok(())
        } else {
            Err(Error::InvalidArgument(format!(
                "tailer id {id:?}: use letters, digits, '.', '_' and '-', not starting with '.'"
            )))
        }
    }

    /// Opens (creating when needed) the slot file for `id` under `dir`.
    pub fn open(dir: &Path, id: &str) -> Result<NamedPosition> {
        NamedPosition::validate(id)?;
        std::fs::create_dir_all(dir)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(format!("{id}.pos")))?;
        if file.metadata()?.len() < SIZE {
            file.set_len(SIZE)?;
        }
        // SAFETY: the file is at least SIZE bytes and stays mapped for the value's lifetime;
        // the one slot is only accessed through an atomic.
        let map = unsafe { MmapOptions::new().len(SIZE as usize).map_mut(&file)? };
        Ok(NamedPosition { map })
    }

    fn slot(&self) -> &AtomicU64 {
        // SAFETY: offset 0 of a page-aligned mapping of at least 8 bytes; AtomicU64 has u64's layout.
        unsafe { &*(self.map.as_ptr() as *const AtomicU64) }
    }

    /// The index of the next excerpt to read, if one was saved.
    pub fn load(&self) -> Option<u64> {
        self.slot().load(Ordering::Acquire).checked_sub(1)
    }

    /// Saves the index of the next excerpt to read.
    pub fn save(&self, index: u64) {
        self.slot()
            .store(index.saturating_add(1), Ordering::Release);
    }
}
