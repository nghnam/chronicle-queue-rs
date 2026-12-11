//! Human-readable dumps of a queue (spec D-1).

use std::fmt::Write;

use crate::error::Result;
use crate::queue::ChronicleQueue;
use crate::store::{DATA_START, Record};

fn printable(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.chars().any(|c| c.is_control() && c != '\t')).then_some(text)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{b:02x}");
    }
    out
}

impl ChronicleQueue {
    /// Every excerpt with its index, cycle, sequence and length; payloads as text when they are
    /// printable UTF-8, as hex otherwise. `include_metadata` adds the queue's own records (index
    /// arrays, discarded excerpts, end-of-file markers) as lines starting with `metadata`.
    pub fn dump(&self, include_metadata: bool) -> Result<String> {
        let q = &self.inner;
        let rc = q.roll_cycle;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "# queue {} roll_cycle={} epoch={}",
            q.dir.display(),
            rc.name(),
            q.epoch
        );
        for cycle in q.cycles()? {
            let Some(mut store) = q.open_store(cycle, false)? else {
                continue;
            };
            let _ = writeln!(out, "# cycle {cycle} file {}", rc.file_name(cycle, q.epoch));
            let (mut pos, mut seq) = (DATA_START, 0u64);
            loop {
                match store.read_at(pos)? {
                    Record::Excerpt {
                        len,
                        metadata: false,
                        next,
                    } => {
                        let payload = store.payload(pos, len);
                        let body = match printable(payload) {
                            Some(text) => format!("text: {text}"),
                            None => format!("hex: {}", hex(payload)),
                        };
                        let _ = writeln!(
                            out,
                            "index={:#x} cycle={cycle} seq={seq} len={len} {body}",
                            rc.to_index(cycle, seq)
                        );
                        seq += 1;
                        pos = next;
                    }
                    Record::Excerpt {
                        len,
                        metadata: true,
                        next,
                    } => {
                        if include_metadata {
                            let _ = writeln!(out, "metadata pos={pos} len={len}");
                        }
                        pos = next;
                    }
                    Record::EndOfFile => {
                        if include_metadata {
                            let _ = writeln!(out, "metadata pos={pos} end of file");
                        }
                        break;
                    }
                    Record::NotComplete { len } => {
                        if include_metadata {
                            let _ = writeln!(out, "metadata pos={pos} len={len} incomplete");
                        }
                        break;
                    }
                    Record::Empty => break,
                }
            }
        }
        Ok(out)
    }
}
