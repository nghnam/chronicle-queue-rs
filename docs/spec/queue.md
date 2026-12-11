# chronicle-queue-rs specification

This is the specification the factory builds against. It is derived from Chronicle Queue (Java,
`net.openhft.chronicle.queue`, the `SingleChronicleQueue` implementation) and keeps its **semantics**:
what an appender and a tailer do, how indexes are formed and how a queue rolls from one cycle file to
the next. It deliberately does **not** keep the Java file format: files written by this crate are not
readable by Java and vice versa (decision locked 2026-12-11). Each rule has an id; task contracts and
tests cite them.

This file is part of the control plane: factory tasks may not edit it (`protected` in
`.factory/config.yaml`). A human changes it in a PR when a decision changes.

## 1. Time and roll cycles

**RC-1 Cycle number.** A roll cycle has a length in milliseconds and an epoch (default 0). The
current cycle is `floor((now_millis - epoch) / length)`, as an `i32`/`u32`-ranged non-negative integer.
Time comes from a `TimeProvider`; the default reads the system clock, and a settable provider exists
for tests (Java `SetTimeProvider`).

**RC-2 Named cycles.** Every Java roll cycle exists with the same name (Rust `UPPER_SNAKE` →
`CamelCase` is allowed), length, default index count and default index spacing:

| Name | Length | Index count | Index spacing | File-name pattern |
|---|---|---:|---:|---|
| FIVE_MINUTELY | 5 min | 2048 | 256 | `yyyyMMdd-HHmm'V'` |
| TEN_MINUTELY | 10 min | 2048 | 256 | `yyyyMMdd-HHmm'X'` |
| TWENTY_MINUTELY | 20 min | 2048 | 256 | `yyyyMMdd-HHmm'XX'` |
| HALF_HOURLY | 30 min | 2048 | 256 | `yyyyMMdd-HHmm'H'` |
| FAST_HOURLY | 1 h | 4096 | 256 | `yyyyMMdd-HH'F'` |
| TWO_HOURLY | 2 h | 4096 | 256 | `yyyyMMdd-HH'II'` |
| FOUR_HOURLY | 4 h | 4096 | 256 | `yyyyMMdd-HH'IV'` |
| SIX_HOURLY | 6 h | 4096 | 256 | `yyyyMMdd-HH'VI'` |
| FAST_DAILY | 1 day | 4096 | 256 | `yyyyMMdd'F'` |
| WEEKLY | 7 days, epoch 259_200_000 (a Sunday) | 4096 | 256 | `yyyyMMdd'W'` (date the week starts; Java uses a week-year pattern) |
| MINUTELY | 1 min | 2048 | 16 | `yyyyMMdd-HHmm` |
| HOURLY | 1 h | 4096 | 16 | `yyyyMMdd-HH` |
| DAILY | 1 day | 8192 | 64 | `yyyyMMdd` |
| LARGE_HOURLY | 1 h | 8192 | 64 | `yyyyMMdd-HH'L'` |
| LARGE_DAILY | 1 day | 32768 | 128 | `yyyyMMdd'L'` |
| XLARGE_DAILY | 1 day | 32768 | 256 | `yyyyMMdd'X'` |
| HUGE_DAILY | 1 day | 32768 | 1024 | `yyyyMMdd'H'` |
| SMALL_DAILY | 1 day | 8192 | 8 | `yyyyMMdd'S'` |
| LARGE_HOURLY_SPARSE | 1 h | 4096 | 1024 | `yyyyMMdd-HH'LS'` |
| LARGE_HOURLY_XSPARSE | 1 h | 2048 | 1048576 | `yyyyMMdd-HH'LX'` |
| HUGE_DAILY_XSPARSE | 1 day | 16384 | 1048576 | `yyyyMMdd'HX'` |
| TEST_SECONDLY | 1 s | 2048 | 4 | `yyyyMMdd-HHmmss'T'` |
| TEST4_SECONDLY | 1 s | 32 | 4 | `yyyyMMdd-HHmmss'T4'` |
| TEST_HOURLY | 1 h | 16 | 4 | `yyyyMMdd-HH'T'` |
| TEST_DAILY | 1 day | 8 | 1 | `yyyyMMdd'T1'` |
| TEST2_DAILY | 1 day | 16 | 2 | `yyyyMMdd'T2'` |
| TEST4_DAILY | 1 day | 32 | 4 | `yyyyMMdd'T4'` |
| TEST8_DAILY | 1 day | 128 | 8 | `yyyyMMdd'T8'` |

The default roll cycle of a new queue is FAST_DAILY.

**RC-3 Index arithmetic** (Java `RollCycleArithmetic`). With `index_count = next_power_of_two(count, min 8)`
and `index_spacing = next_power_of_two(spacing, min 1)`:
`cycle_shift = max(32, log2(index_count) * 2 + log2(index_spacing))`, `sequence_mask = (1 << cycle_shift) - 1`,
`to_index(cycle, seq) = (cycle << cycle_shift) + (seq & sequence_mask)`, `to_sequence(index) = index & sequence_mask`,
`to_cycle(index) = index >> cycle_shift` (as a non-negative 31-bit value),
`max_messages_per_cycle = min(sequence_mask, index_count² × index_spacing)`.

**RC-4 File names.** A cycle's file is `<pattern applied to the cycle's start time in UTC>.cqr` in the
queue directory. Names parse back to the same cycle number. Pattern letters: `yyyy MM dd HH mm ss`;
text in single quotes is literal.

## 2. The queue

**Q-1 Builder.** `ChronicleQueue::builder(path)` with optional `roll_cycle`, `epoch`, `time_provider`,
`block_size` (bytes a cycle file grows by; default 64 MiB, minimum 64 KiB) and `read_only`. `build()`
creates the directory when it is missing (not when read-only).

**Q-2 Metadata.** The directory holds `metadata.cqm` recording the format version, roll cycle name,
epoch, index count and index spacing. A queue opened later uses the recorded roll cycle and epoch,
whatever the builder says; it fails if the format version is unknown.

**Q-3 Cycles on disk.** `first_cycle()` / `last_cycle()` are the lowest and highest cycle with a file;
none when the queue is empty. Gaps (cycles with no file) are normal.

**Q-4 First and last index.** `first_index()` is the index of the first excerpt in the first cycle;
`last_index()` the index of the last excerpt written; both are absent for an empty queue.

## 3. Excerpts and the store file

**S-1 Excerpt.** An excerpt is an opaque byte payload (Java's "document"). Metadata excerpts exist for
the queue's own records (index blocks, end of file) and are never returned to a tailer unless asked.

**S-2 Header word.** Each excerpt is preceded by a 32-bit little-endian header: bit 31
`NOT_COMPLETE` (being written), bit 30 `META_DATA`, bits 0–29 the payload length. A zero header
means nothing has been written there yet. Excerpts start on 4-byte boundaries (payload padded).
A published, non-metadata excerpt is therefore never empty: its header would be zero. Empty
payloads are not stored (A-1, A-2), as Java treats a zero-length complete header as not ready.
(Amended 2026-12-11: cq-core-t02 found the ambiguity.)

**S-3 Atomic visibility.** A writer first claims a header as `NOT_COMPLETE`, writes the payload, then
publishes the final header with release ordering. A reader that sees `NOT_COMPLETE` or zero treats
the excerpt as not yet available and never returns a partial payload.

**S-4 End of file.** When the queue rolls past a cycle, the writer appends an end-of-file marker to
the old cycle's file. A reader at that marker moves on to the next cycle that has a file.

**S-5 Growth.** A store file grows in `block_size` steps; an excerpt larger than what fits is still
written (the file grows enough). An excerpt payload is at most `2^30 - 1` bytes.

## 4. Appender

**A-1 Append.** `write_bytes(&[u8])` and `write_text(&str)` append one excerpt to the current cycle,
returning (and remembering as `last_index_appended()`) its index. An empty payload fails with
`InvalidArgument` and appends nothing.

**A-2 Document context.** `writing_document()` returns a guard that accepts writes; the excerpt is
published on `commit()`. Dropping the guard without committing (or calling `rollback()`) leaves no
excerpt visible and no gap in sequence numbers. Committing a guard nothing was written to publishes
nothing and returns no index.

**A-3 Roll.** If the current cycle (RC-1) is later than the cycle of the last write, the appender
writes the end-of-file marker into the old file and starts the new cycle at sequence 0.

**A-4 Several appenders.** Any number of appenders, in any number of threads or processes, may write
the same queue. Each excerpt is written whole, excerpts never interleave, and every index is unique
and increasing in file order.

**A-5 Recovery.** An appender that obtains the write lock and finds a `NOT_COMPLETE` header (its
writer died mid-write) overwrites it as a discarded metadata excerpt and continues after it. The
lost excerpt never becomes visible and does not consume a sequence number.

**A-6 Full cycle.** Appending beyond `max_messages_per_cycle` fails with an error rather than
corrupting the index.

## 5. Index

**I-1 Tiered index.** Each cycle keeps an index of every `index_spacing`-th excerpt: a primary
array of `index_count` slots pointing at secondary arrays of `index_count` positions. Looking up a
sequence number costs two array reads plus a scan of fewer than `index_spacing` excerpts.

**I-2 Index of an excerpt.** Every excerpt read or written has `index = to_index(cycle, sequence)`,
where sequence counts the non-metadata excerpts of the cycle from 0.

**I-3 Excerpts in a cycle.** `excerpts_in_cycle(cycle)` returns how many excerpts the cycle holds.

## 6. Tailer

**T-1 Sequential read.** `read_bytes()` / `read_text()` / `reading_document()` return the next
excerpt in the tailer's direction, or nothing when none is available yet. A tailer that returned
nothing returns the excerpt once it is written (tailers poll; they never block).

**T-2 Position.** `index()` is the index of the excerpt the next read returns. A fresh tailer starts
at `first_index()` (or waits at the start of the queue when it is empty).

**T-3 Seek.** `move_to_index(i)` returns true and positions the tailer at `i` when that excerpt
exists; otherwise false, leaving the state (T-6) describing why. `move_to_cycle(c)` positions at the
start of cycle `c`. `to_start()` goes to `first_index()`; `to_end()` positions after the last excerpt,
so the next forward read returns only excerpts written later.

**T-4 Direction.** `direction(Forward | Backward | None)`. Backward reads return excerpts in
decreasing index order, crossing cycle boundaries; after `to_end()` a backward read returns the
last excerpt. `None` reads without moving.

**T-5 Rollback.** Dropping a reading guard without consuming it (`rollback()`) leaves the tailer
where it was.

**T-6 State.** `state()` is one of `Uninitialised`, `FoundInCycle`, `EndOfCycle`,
`NotReachedInCycle`, `BeyondStartOfCycle`, `CycleNotFound`, with the Java meanings.

**T-7 Named tailers.** `create_tailer_named(id)` returns a tailer whose position persists in the
queue directory: a new tailer with the same id, in this or another process, resumes after the last
excerpt the previous one read.

## 7. Tools

**D-1 Dump.** `queue.dump()` and a `cq-dump <dir>` binary print every excerpt with its index, cycle
and length, payloads as UTF-8 text when valid and hex otherwise, plus metadata excerpts when asked.
