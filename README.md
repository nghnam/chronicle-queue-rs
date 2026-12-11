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
- **Benchmarking**: `cq-bench` (see [Performance](#performance)).

Not included: Java file compatibility, Chronicle Wire serialisation and method writers, replication, pretouchers, async mode.

## Performance

One full run of `cq-bench` on 2026-12-11 (rustc 1.94.1, macOS 26.7.3, 48 GB RAM, internal SSD). Your numbers will differ: reproduce them with

```sh
cargo run --release --bin cq-bench            # full run, about 25 s, writes ~2 GB to a temp dir it then deletes
cargo run --release --bin cq-bench -- --quick # seconds; sizes too small to quote
cargo run --release --bin cq-bench -- --gate --metrics # `name value` lines for the bench gate
```

Machine: Apple M4 Pro, 14 logical cores, macos aarch64. Mode: full, release build. Roll cycle FAST_DAILY, block size 64 MiB.

#### Append throughput

One appender, one thread.

| Payload | Excerpts | Excerpts/s | MB/s |
|---|---:|---:|---:|
| 16 B | 2,000,000 | 2,170,300 | 34.7 |
| 256 B | 2,000,000 | 2,142,169 | 548.4 |
| 4096 B | 250,000 | 1,175,834 | 4816.2 |

#### Read throughput

One tailer reading the 256-byte queue from the start.

| Excerpts | Excerpts/s | MB/s |
|---:|---:|---:|
| 2,000,000 | 27,723,966 | 7097.3 |

#### Random seek

`move_to_index` plus a read, at 100,000 random indexes of the 256-byte queue (µs).

| Build | mean | p50 | p99 | max |
|---|---:|---:|---:|---:|
| before cq-perf-t01 | 44.31 | 43.58 | 69.25 | 2235.50 |
| after cq-perf-t01 (tailer reuses open cycle files) | 2.96 | 2.88 | 6.42 | 32.50 |

#### One-way latency

An appender thread writes 64-byte excerpts at 100,000/s; a tailer thread polls and measures from just before the write to just after the read (µs; first 10% discarded as warm-up).

| p50 | p90 | p99 | p99.9 | max |
|---:|---:|---:|---:|---:|
| 0.38 | 0.42 | 0.92 | 11.00 | 1081.25 |

#### Concurrent appenders

2,000,000 64-byte excerpts in total, split across appender threads (each has its own appender; they serialise on the queue's write lock).

| Threads | Before cq-perf-t02 | After cq-perf-t02 |
|---|---:|---:|
| 1 thread | 2,100,615 | 2,110,244 |
| 2 threads | 1,429,050 | 9,147,793 |
| 4 threads | 531,130 | 3,574,072 |

What the numbers say:

- **Appending** runs at about 2 million excerpts/s for small payloads, and is bound by bytes for large ones (about 4.8 GB/s at 4 KiB, page cache, before any fsync). Every append takes the cross-process write lock (an `flock` pair), which sets the floor for small excerpts.
- **Reading** sequentially is about 13 times faster than appending: a tailer only reads mapped memory.
- **One-way latency** between threads is under 1 µs up to p99. The tail (p99.9 and max) is OS scheduling and page faults on a laptop that is not tuned for latency (no core isolation).
- **Random seeks** took 44 µs because `move_to_index` reopened and re-mapped the cycle file on every call. Since cq-perf-t01 the tailer reuses the cycle files it has open, and a seek is an index lookup plus a scan of up to `index_spacing` (256) excerpts: about 3 µs, 15 times faster.
- **Several appender threads** used to lower total throughput: 0.53 M/s with 4 threads. Each thread paid two `flock` syscalls per excerpt and queued on the mutex. cq-perf-t02 changed two things:
  - Appenders of one queue share one writer.
  - A thread that finishes writing while others in the process wait hands the `flock` straight to the next thread, up to 64 times before releasing it so other processes get a turn.

  With 2 threads the result is 9.1 M/s; with 4 threads, 3.6 M/s, now limited by the mutex. A single appender still pays the `flock` pair on every excerpt (about 2.1 M/s), which is the price of being safe across processes.
- **Run-to-run noise**: the tables come from runs before and after each change on the same machine. The latency tail in particular varies between runs.

## Development

`cargo fmt`, `cargo clippy --all-targets` (a ratchet: no new warnings) and `cargo test`. Read `AGENTS.md` before changing anything.
