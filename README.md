# chronicle-queue-rs

A persisted, memory-mapped, rolling append-only queue for Rust, with the semantics of [Chronicle Queue](https://github.com/OpenHFT/Chronicle-Queue): appenders write excerpts to cycle files that roll by time, and tailers read them back at their own pace, forward or backward, by index, from any process. The file format is this crate's own; it does not read Java's `.cq4` files.

The specification is [`docs/spec/queue.md`](docs/spec/queue.md). The crate is built by the [software factory](docs/plans/core.md): every change is a task contract, tests come first, and deterministic gates decide.

## Example

```rust
use chronicle_queue::{ChronicleQueue, RollCycle, TailerDirection};
use std::io::Write;

# fn main() -> chronicle_queue::Result<()> {
# let dir = std::env::temp_dir().join(format!("cq-readme-{}", std::process::id()));
let queue = ChronicleQueue::builder(&dir)
    .roll_cycle(RollCycle::FAST_HOURLY)
    .build()?;

let mut appender = queue.create_appender()?;
let first = appender.write_text("hello")?;
let mut doc = appender.writing_document()?;
doc.write_all(b"written ")?;
doc.write_all(b"in pieces")?;
doc.commit()?;

let mut tailer = queue.create_tailer()?;
assert_eq!(tailer.read_text()?.as_deref(), Some("hello"));
assert_eq!(tailer.read_text()?.as_deref(), Some("written in pieces"));
assert_eq!(tailer.read_text()?, None); // nothing more yet: tailers poll

tailer.direction(TailerDirection::Backward).to_end()?;
assert_eq!(tailer.read_text()?.as_deref(), Some("written in pieces"));
assert!(tailer.move_to_index(first)?);

// A named tailer remembers where it stopped, across restarts and processes.
let mut billing = queue.create_tailer_named("billing")?;
billing.read_text()?;
# drop(billing); drop(tailer); drop(appender);
# std::fs::remove_dir_all(&dir).ok();
# Ok(())
# }
```

## Features

- **Roll cycles**: all 28 Java roll cycles (from `TEST_SECONDLY` to `WEEKLY`), with Chronicle's index arithmetic.
- **Appending**: excerpts and document contexts that publish on `commit()`. Writers serialise across threads and processes with a lock file, and an excerpt abandoned by a crashed writer is recovered.
- **Index**: a tiered index per cycle makes `move_to_index` O(1) plus a short scan. Also `to_start`, `to_end` and `move_to_cycle`.
- **Tailers**: forward, backward or in place; `TailerState`; named tailers with a persisted position.
- **Inspecting**: `queue.dump()` and `cq-dump <dir> [--metadata]`.

Not included: Java file compatibility, Chronicle Wire serialisation and method writers, replication, pretouchers, async mode.

## Development

`cargo fmt`, `cargo clippy --all-targets` (a ratchet: no new warnings) and `cargo test`. Read `AGENTS.md` before changing anything.
