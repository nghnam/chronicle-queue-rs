//! One cycle's store file (spec §3): a fixed header, then excerpts, each preceded by a 32-bit
//! header word (S-2), published atomically (S-3), closed by an end-of-file marker (S-4), in a
//! memory-mapped file that grows in `block_size` steps (S-5).
//!
//! File layout (little-endian):
//!
//! | Offset | Size | Field |
//! |---|---|---|
//! | 0 | 8 | magic `CQRSTORE` |
//! | 8 | 4 | format version (1) |
//! | 12 | 4 | cycle |
//! | 16 | 8 | primary index position (0 = none yet; see the index, spec §5) |
//! | 24 | 8 | write hint: position after the last excerpt (0 = none) |
//! | 32 | 8 | write hint: excerpts before that position |
//! | 40 | 24 | reserved |
//! | 64 | … | excerpts |
//!
//! This is a low-level building block: it does not lock. Callers serialise writers.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use memmap2::{Mmap, MmapMut, MmapOptions};

use crate::error::{Error, Result};

mod index;
mod named;
pub use index::Index;
pub use named::NamedPosition;

/// Bit 31: the excerpt is being written.
pub const NOT_COMPLETE: u32 = 0x8000_0000;
/// Bit 30: a metadata excerpt (the queue's own records).
pub const META_DATA: u32 = 0x4000_0000;
/// Bits 0–29: the payload length.
pub const LENGTH_MASK: u32 = 0x3FFF_FFFF;
/// The end-of-file marker. No header a writer produces has every bit set: metadata excerpts are
/// far shorter than `LENGTH_MASK`.
pub const END_OF_FILE: u32 = 0xFFFF_FFFF;
/// Where the first excerpt starts.
pub const DATA_START: u64 = 64;
/// The smallest block size a store grows by.
pub const MIN_BLOCK_SIZE: u64 = 64 * 1024;

const MAGIC: &[u8; 8] = b"CQRSTORE";
const VERSION: u32 = 1;
const CYCLE_AT: usize = 12;
const INDEX_AT: usize = 16;
const HINT_POS_AT: u64 = 24;
const HINT_SEQ_AT: u64 = 32;

/// Header-word encoding (S-2).
pub struct Header;

impl Header {
    /// The header word of an excerpt of `len` bytes.
    pub fn encode(len: usize, metadata: bool, not_complete: bool) -> Result<u32> {
        if len > LENGTH_MASK as usize {
            return Err(Error::InvalidArgument(format!(
                "excerpt of {len} bytes exceeds the {LENGTH_MASK}-byte limit"
            )));
        }
        let mut h = len as u32;
        if metadata {
            h |= META_DATA;
        }
        if not_complete {
            h |= NOT_COMPLETE;
        }
        Ok(h)
    }

    pub fn length(header: u32) -> usize {
        (header & LENGTH_MASK) as usize
    }
}

/// The position after an excerpt of `len` bytes at `pos` (payloads are padded to 4 bytes).
pub fn next_position(pos: u64, len: usize) -> u64 {
    pos + 4 + ((len as u64 + 3) & !3)
}

/// What sits at a position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Record {
    /// Nothing written yet.
    Empty,
    /// A writer claimed it and has not published (S-3): not readable.
    NotComplete { len: usize },
    /// A published excerpt; `next` is where the following one starts.
    Excerpt {
        len: usize,
        metadata: bool,
        next: u64,
    },
    /// The end-of-file marker (S-4).
    EndOfFile,
}

enum Map {
    Read(Mmap),
    Write(MmapMut),
}

impl Map {
    fn ptr(&self) -> *const u8 {
        match self {
            Map::Read(m) => m.as_ptr(),
            Map::Write(m) => m.as_ptr(),
        }
    }

    fn len(&self) -> usize {
        match self {
            Map::Read(m) => m.len(),
            Map::Write(m) => m.len(),
        }
    }
}

/// A handle on one cycle file. Several handles (in one or several processes) may map the same file.
pub struct StoreFile {
    path: PathBuf,
    file: File,
    map: Map,
    cycle: u32,
    block_size: u64,
    writable: bool,
}

impl StoreFile {
    /// Creates a new store file for `cycle`, `block_size` bytes long (at least [`MIN_BLOCK_SIZE`]).
    /// Fails with `AlreadyExists` if the file exists. The file is built under a temporary name and
    /// linked into place whole, so no reader ever sees it half-created.
    pub fn create(path: impl AsRef<Path>, cycle: u32, block_size: u64) -> Result<StoreFile> {
        let path = path.as_ref();
        if path.exists() {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} exists", path.display()),
            )));
        }
        let block_size = block_size.max(MIN_BLOCK_SIZE);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("store");
        let tmp = path.with_file_name(format!(
            ".{name}.{}.{:?}.tmp",
            std::process::id(),
            std::thread::current().id()
        ));
        let built = (|| -> Result<()> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            file.set_len(block_size)?;
            let mut map = map_file(&file, block_size, true)?;
            if let Map::Write(m) = &mut map {
                m[..8].copy_from_slice(MAGIC);
                m[8..12].copy_from_slice(&VERSION.to_le_bytes());
                m[CYCLE_AT..CYCLE_AT + 4].copy_from_slice(&cycle.to_le_bytes());
            }
            Ok(())
        })();
        let linked = built.and_then(|()| std::fs::hard_link(&tmp, path).map_err(Error::Io));
        let _ = std::fs::remove_file(&tmp);
        linked?;
        let mut store = StoreFile::open(path, block_size, true)?;
        store.cycle = cycle;
        Ok(store)
    }

    /// Opens an existing store file.
    pub fn open(path: impl AsRef<Path>, block_size: u64, writable: bool) -> Result<StoreFile> {
        let path = path.as_ref();
        let file = OpenOptions::new().read(true).write(writable).open(path)?;
        StoreFile::map(path, file, block_size.max(MIN_BLOCK_SIZE), writable)
    }

    fn map(path: &Path, file: File, block_size: u64, writable: bool) -> Result<StoreFile> {
        let len = file.metadata()?.len();
        if len < DATA_START {
            return Err(Error::Corrupt(format!(
                "{}: {len} bytes is shorter than the file header",
                path.display()
            )));
        }
        let map = map_file(&file, len, writable)?;
        let mut store = StoreFile {
            path: path.to_path_buf(),
            file,
            map,
            cycle: 0,
            block_size,
            writable,
        };
        let head = store.bytes(0, DATA_START as usize);
        if head[..8] != MAGIC[..] && head[..8] != [0; 8] {
            return Err(Error::Corrupt(format!(
                "{}: not a store file",
                path.display()
            )));
        }
        if head[..8] == MAGIC[..] {
            let version = u32::from_le_bytes([head[8], head[9], head[10], head[11]]);
            if version != VERSION {
                return Err(Error::Corrupt(format!(
                    "{}: unknown format version {version}",
                    path.display()
                )));
            }
        }
        let c = &head[CYCLE_AT..CYCLE_AT + 4];
        store.cycle = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file's cycle. Read from the header each time: a handle may open the file while its
    /// creator is still writing the header.
    pub fn cycle(&self) -> u32 {
        if self.cycle != 0 {
            return self.cycle;
        }
        self.atomic_u32(CYCLE_AT as u64).load(Ordering::Acquire)
    }

    pub fn is_writable(&self) -> bool {
        self.writable
    }

    fn bytes(&self, at: usize, len: usize) -> &[u8] {
        debug_assert!(at + len <= self.map.len());
        // SAFETY: the range lies inside the mapping (callers check against `map.len()`), and the
        // mapping lives as long as `self`. Other writers only ever append to bytes no published
        // header covers, so bytes behind a published header are stable.
        unsafe { std::slice::from_raw_parts(self.map.ptr().add(at), len) }
    }

    fn atomic_u32(&self, at: u64) -> &AtomicU32 {
        debug_assert!(at.is_multiple_of(4) && at + 4 <= self.map.len() as u64);
        // SAFETY: `at` is 4-aligned and in bounds, the mapping is page-aligned, and AtomicU32 has
        // the layout of u32. All access to header words goes through atomics, in every process.
        unsafe { &*(self.map.ptr().add(at as usize) as *const AtomicU32) }
    }

    fn atomic_u64(&self, at: u64) -> &AtomicU64 {
        debug_assert!(at.is_multiple_of(8) && at + 8 <= self.map.len() as u64);
        // SAFETY: as `atomic_u32`, with 8-byte alignment.
        unsafe { &*(self.map.ptr().add(at as usize) as *const AtomicU64) }
    }

    /// Re-maps the file when another handle grew it past what this handle maps.
    fn refresh(&mut self, need: u64) -> Result<bool> {
        if need <= self.map.len() as u64 {
            return Ok(true);
        }
        let len = self.file.metadata()?.len();
        if len > self.map.len() as u64 {
            self.map = map_file(&self.file, len, self.writable)?;
        }
        Ok(need <= self.map.len() as u64)
    }

    /// Grows the file (in `block_size` steps) so `need` bytes fit.
    fn ensure(&mut self, need: u64) -> Result<()> {
        if self.refresh(need)? {
            return Ok(());
        }
        if !self.writable {
            return Err(Error::InvalidArgument("the store is read-only".into()));
        }
        let len = need.div_ceil(self.block_size) * self.block_size;
        self.file.set_len(len)?;
        self.map = map_file(&self.file, len, true)?;
        Ok(())
    }

    /// The raw header word at `pos` (0 when beyond the file).
    pub fn header_at(&self, pos: u64) -> u32 {
        if pos + 4 > self.map.len() as u64 {
            return 0;
        }
        self.atomic_u32(pos).load(Ordering::Acquire)
    }

    /// What sits at `pos`.
    pub fn read_at(&mut self, pos: u64) -> Result<Record> {
        if !pos.is_multiple_of(4) || pos < DATA_START {
            return Err(Error::InvalidArgument(format!(
                "bad excerpt position {pos}"
            )));
        }
        if !self.refresh(pos + 4)? {
            return Ok(Record::Empty);
        }
        let h = self.header_at(pos);
        Ok(match h {
            0 => Record::Empty,
            END_OF_FILE => Record::EndOfFile,
            _ if h & NOT_COMPLETE != 0 => Record::NotComplete {
                len: Header::length(h),
            },
            _ => {
                let len = Header::length(h);
                let next = next_position(pos, len);
                if !self.refresh(next)? {
                    return Err(Error::Corrupt(format!(
                        "{}: excerpt at {pos} runs past the end of the file",
                        self.path.display()
                    )));
                }
                Record::Excerpt {
                    len,
                    metadata: h & META_DATA != 0,
                    next,
                }
            }
        })
    }

    /// The payload of the excerpt at `pos` (after [`read_at`](Self::read_at) returned it).
    pub fn payload(&self, pos: u64, len: usize) -> &[u8] {
        self.bytes(pos as usize + 4, len)
    }

    fn check_writable(&self, pos: u64) -> Result<()> {
        if !self.writable {
            return Err(Error::InvalidArgument("the store is read-only".into()));
        }
        if !pos.is_multiple_of(4) || pos < DATA_START {
            return Err(Error::InvalidArgument(format!(
                "bad excerpt position {pos}"
            )));
        }
        Ok(())
    }

    /// Step 1 of a write: marks the header at `pos` NOT_COMPLETE with the final length, growing
    /// the file so the payload and the next header fit.
    pub fn claim(&mut self, pos: u64, len: usize, metadata: bool) -> Result<()> {
        self.check_writable(pos)?;
        if len == 0 && !metadata {
            // Its published header would be 0, which means "nothing written" (S-2).
            return Err(Error::InvalidArgument(
                "an empty excerpt cannot be stored".into(),
            ));
        }
        let header = Header::encode(len, metadata, true)?;
        self.ensure(next_position(pos, len) + 4)?;
        let slot = self.atomic_u32(pos);
        match slot.compare_exchange(0, header, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => Ok(()),
            Err(END_OF_FILE) => Err(Error::InvalidArgument(format!(
                "{}: the cycle is closed (end of file at {pos})",
                self.path.display()
            ))),
            Err(other) => Err(Error::InvalidArgument(format!(
                "position {pos} is taken (header {other:#010x})"
            ))),
        }
    }

    /// Step 2: the payload of a claimed excerpt.
    pub fn write_payload(&mut self, pos: u64, payload: &[u8]) -> Result<()> {
        self.check_writable(pos)?;
        let h = self.header_at(pos);
        if h & NOT_COMPLETE == 0 || h == END_OF_FILE || Header::length(h) != payload.len() {
            return Err(Error::InvalidArgument(format!(
                "position {pos} is not claimed for {} bytes",
                payload.len()
            )));
        }
        if let Map::Write(m) = &mut self.map {
            let at = pos as usize + 4;
            m[at..at + payload.len()].copy_from_slice(payload);
        }
        Ok(())
    }

    /// Step 3: publishes the claimed excerpt at `pos` (release ordering, S-3).
    pub fn publish(&mut self, pos: u64) -> Result<u64> {
        self.check_writable(pos)?;
        let h = self.header_at(pos);
        if h & NOT_COMPLETE == 0 || h == END_OF_FILE {
            return Err(Error::InvalidArgument(format!(
                "position {pos} is not claimed"
            )));
        }
        self.atomic_u32(pos)
            .store(h & !NOT_COMPLETE, Ordering::Release);
        Ok(next_position(pos, Header::length(h)))
    }

    /// Claims, writes and publishes one excerpt; returns where the next one goes.
    pub fn append(&mut self, pos: u64, payload: &[u8], metadata: bool) -> Result<u64> {
        self.claim(pos, payload.len(), metadata)?;
        self.write_payload(pos, payload)?;
        self.publish(pos)
    }

    /// Turns an abandoned NOT_COMPLETE header into a discarded metadata excerpt (spec A-5).
    /// Returns where the next excerpt goes.
    pub fn discard_incomplete(&mut self, pos: u64) -> Result<u64> {
        self.check_writable(pos)?;
        let h = self.header_at(pos);
        if h & NOT_COMPLETE == 0 || h == END_OF_FILE {
            return Err(Error::InvalidArgument(format!(
                "position {pos} is not incomplete"
            )));
        }
        let len = Header::length(h);
        self.atomic_u32(pos)
            .store(META_DATA | len as u32, Ordering::Release);
        Ok(next_position(pos, len))
    }

    /// Writes the end-of-file marker at `pos` (S-4).
    pub fn write_end_of_file(&mut self, pos: u64) -> Result<()> {
        self.check_writable(pos)?;
        self.ensure(pos + 4)?;
        match self.atomic_u32(pos).compare_exchange(
            0,
            END_OF_FILE,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) | Err(END_OF_FILE) => Ok(()),
            Err(other) => Err(Error::InvalidArgument(format!(
                "position {pos} is taken (header {other:#010x})"
            ))),
        }
    }

    /// The position of the first header that is empty, incomplete or the end-of-file marker.
    pub fn end_of_data(&mut self) -> Result<u64> {
        self.scan_from(DATA_START).map(|(pos, _)| pos)
    }

    /// Walks published excerpts from `pos`; returns where the walk stopped and what is there.
    pub fn scan_from(&mut self, mut pos: u64) -> Result<(u64, Record)> {
        loop {
            match self.read_at(pos)? {
                Record::Excerpt { next, .. } => pos = next,
                other => return Ok((pos, other)),
            }
        }
    }

    /// Whether the cycle is closed by an end-of-file marker.
    pub fn is_end_of_file_written(&mut self) -> Result<bool> {
        Ok(matches!(self.scan_from(DATA_START)?.1, Record::EndOfFile))
    }

    /// The primary index's position (0 when there is none yet).
    pub fn index_position(&self) -> u64 {
        self.atomic_u64(INDEX_AT as u64).load(Ordering::Acquire)
    }

    /// Records the primary index's position once; returns the position in force.
    pub fn set_index_position(&mut self, pos: u64) -> Result<u64> {
        self.check_writable(DATA_START)?;
        match self.atomic_u64(INDEX_AT as u64).compare_exchange(
            0,
            pos,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(pos),
            Err(existing) => Ok(existing),
        }
    }

    /// The write hint: (position after the last excerpt, excerpts before it), as the last writer
    /// left it. (0, 0) when no writer has set it. Only trustworthy under the write lock, and even
    /// then possibly stale (behind): callers validate it.
    pub fn write_hint(&self) -> (u64, u64) {
        (
            self.atomic_u64(HINT_POS_AT).load(Ordering::Acquire),
            self.atomic_u64(HINT_SEQ_AT).load(Ordering::Acquire),
        )
    }

    /// Records the write hint. Writers call this while holding the write lock.
    pub fn set_write_hint(&mut self, pos: u64, seq: u64) -> Result<()> {
        self.check_writable(DATA_START)?;
        self.atomic_u64(HINT_SEQ_AT).store(seq, Ordering::Release);
        self.atomic_u64(HINT_POS_AT).store(pos, Ordering::Release);
        Ok(())
    }

    /// A u64 slot inside a metadata excerpt's payload (index arrays live there).
    pub fn slot(&mut self, at: u64) -> Result<&AtomicU64> {
        if !at.is_multiple_of(8) || !self.refresh(at + 8)? {
            return Err(Error::Corrupt(format!("bad index slot {at}")));
        }
        Ok(self.atomic_u64(at))
    }

    /// Flushes the mapping to disk.
    pub fn sync(&self) -> Result<()> {
        if let Map::Write(m) = &self.map {
            m.flush()?;
        }
        Ok(())
    }
}

fn map_file(file: &File, len: u64, writable: bool) -> Result<Map> {
    let len = usize::try_from(len)
        .map_err(|_| Error::InvalidArgument(format!("a {len}-byte file cannot be mapped")))?;
    // SAFETY: the file stays open for the mapping's lifetime (both live in `StoreFile`). Other
    // processes may change the bytes, which is why header words are read through atomics and
    // payloads only after a header published them (S-3).
    Ok(unsafe {
        if writable {
            Map::Write(MmapOptions::new().len(len).map_mut(file)?)
        } else {
            Map::Read(MmapOptions::new().len(len).map(file)?)
        }
    })
}
