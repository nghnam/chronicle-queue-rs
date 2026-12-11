//! `metadata.cqm`: what a queue directory was created with (spec Q-2).

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

use crate::error::{Error, Result};
use crate::roll_cycle::RollCycle;

pub const FILE: &str = "metadata.cqm";
const FORMAT: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metadata {
    pub roll_cycle: RollCycle,
    pub epoch: i64,
}

impl Metadata {
    fn render(&self) -> String {
        let rc = self.roll_cycle;
        format!(
            "format={FORMAT}\nroll_cycle={}\nformat_pattern={}\nlength_millis={}\nepoch={}\nindex_count={}\nindex_spacing={}\n",
            rc.name(),
            rc.format(),
            rc.length_millis(),
            self.epoch,
            rc.index_count(),
            rc.index_spacing()
        )
    }

    fn parse(text: &str) -> Result<Metadata> {
        let get = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .map(str::trim)
                .ok_or_else(|| Error::Corrupt(format!("{FILE}: missing {key}")))
        };
        let num = |key: &str| -> Result<i64> {
            get(key)?
                .parse()
                .map_err(|_| Error::Corrupt(format!("{FILE}: bad {key}")))
        };
        let format = num("format")?;
        if format != FORMAT as i64 {
            return Err(Error::Corrupt(format!(
                "{FILE}: unknown format version {format}"
            )));
        }
        let name = get("roll_cycle")?;
        let count = num("index_count")? as u32;
        let spacing = num("index_spacing")? as u32;
        let roll_cycle = match RollCycle::by_name(name) {
            Some(rc) if rc.index_count() == count && rc.index_spacing() == spacing => rc,
            _ => {
                // A custom cycle: names live as long as the process (there are few of them).
                let name: &'static str = Box::leak(name.to_string().into_boxed_str());
                let pattern: &'static str =
                    Box::leak(get("format_pattern")?.to_string().into_boxed_str());
                RollCycle::custom(name, pattern, num("length_millis")? as u32, count, spacing)
            }
        };
        Ok(Metadata {
            roll_cycle,
            epoch: num("epoch")?,
        })
    }

    /// The directory's metadata; when it has none and `create` holds, `create` is written
    /// (exactly one process wins a race to create it).
    pub fn load_or_create(dir: &Path, create: Option<Metadata>) -> Result<Metadata> {
        let path = dir.join(FILE);
        match fs::read_to_string(&path) {
            Ok(text) => return Metadata::parse(&text),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let Some(meta) = create else {
            return Err(Error::InvalidArgument(format!(
                "{} is not a queue (no {FILE})",
                dir.display()
            )));
        };
        let tmp = dir.join(format!("{FILE}.{}.tmp", std::process::id()));
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(meta.render().as_bytes())?;
            f.sync_all()?;
        }
        let linked = fs::hard_link(&tmp, &path);
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(()) => Ok(meta),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                Metadata::parse(&fs::read_to_string(&path)?)
            }
            Err(e) => Err(e.into()),
        }
    }
}
