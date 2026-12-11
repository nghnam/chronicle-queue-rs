# Plan: Chronicle Queue core in Rust

**Status:** Planned (2026-12-11).

## Plan at a Glance

**Problem:** Chronicle Queue is a Java library: a persisted queue where writers append messages to memory-mapped files that roll over by time, and readers follow at their own pace. There is no Rust version.

**Goal:** When this workstream is complete, a Rust program can create a queue in a directory, append messages from several threads or processes, and read them back in order or by index, forward or backward, with files rolling hourly or daily, and readers that can remember where they stopped.

**In scope:** roll cycles and index arithmetic, the cycle store file, appenders and document contexts, tailers (sequential, seek, backward, named), concurrency and crash recovery, a dump tool.

**Out of scope:** reading or writing Java's `.cq4` files, Chronicle Wire serialisation and method writers, replication, pretouchers, async mode, encryption.

**Approach:**
1. Get the arithmetic right first (roll cycles, file names), because every later task depends on it.
2. Build one cycle file, then the queue, appender and tailer on top of it.
3. Add indexing and seeking, then backward reading, concurrency and named tailers, then the tool.

**First task:** `cq-core-t01`: roll cycles and time. It is pure arithmetic, needs no files, and fixes the index layout every other task uses.

## Locked decisions

| Decision | Choice |
|---|---|
| Compatibility | Chronicle's semantics, own file format (`.cqr`, `metadata.cqm`) |
| Who builds | No model API keys: Claude Code plays the tester and builder roles. Each task's tests go in their own commit before the implementation (the strict flow), and `factory gates` decides |
| Delivery | One PR per task to `nghnam/chronicle-queue-rs`, stacked on unmerged dependencies; the human merge is the approval |
| Sandbox | macOS host, `--no-sandbox` |

## Execution plan

| Milestone | Tasks |
|---|---|
| Arithmetic | t01 |
| One cycle file | t02 |
| Queue, appender, tailer | t03 |
| Index and seek | t04, t05 |
| Several writers | t06 |
| Named tailers, tooling | t07, t08 |

## Task Contracts

```yaml
- id: cq-core-t01
  goal: "Roll cycles, index arithmetic, cycle file names and time providers (spec §1)"
  spec_refs: ["docs/spec/queue.md#1-time-and-roll-cycles"]
  depends_on: []
  non_goals: ["Any file I/O beyond formatting and parsing names", "Roll cycles not in the RC-2 table"]
  acceptance:
    - "Every roll cycle of RC-2 exists with its length, default index count, index spacing and file-name pattern"
    - "to_index, to_sequence, to_cycle, cycle_shift and max_messages_per_cycle follow RC-3 for every named cycle"
    - "current cycle follows RC-1 with a settable time provider, including WEEKLY's Sunday epoch"
    - "file names follow RC-4 and parse back to the same cycle for every named cycle"
  verification: ["cargo test --test roll_cycle"]
  risk: low
  scope: ["src/lib.rs", "src/roll_cycle.rs", "src/time.rs", "src/error.rs", "tests/**"]
  invariants: ["to_cycle(to_index(c, s)) == c and to_sequence(to_index(c, s)) == s for s < max_messages_per_cycle"]
  edge_cases: ["cycle 0 (the epoch itself)", "the last millisecond of a cycle", "index counts that are not powers of two are rounded up", "dates past 2038"]

- id: cq-core-t02
  goal: "The cycle store file: header words, excerpt append and read, end-of-file marker, growth (spec §3)"
  spec_refs: ["docs/spec/queue.md#3-excerpts-and-the-store-file"]
  depends_on: [cq-core-t01]
  non_goals: ["Indexing (t04)", "Locking between writers (t06)", "The queue directory and roll (t03)"]
  acceptance:
    - "A store file can be created for a cycle, reopened, and its excerpts read back in order with their payloads"
    - "Header words follow S-2: NOT_COMPLETE and META_DATA bits, 30-bit length, 4-byte alignment"
    - "A reader never returns an excerpt whose header is zero or NOT_COMPLETE (S-3)"
    - "An end-of-file marker is recognised and nothing is appended after it (S-4)"
    - "Writing past the mapped size grows the file by block_size, and an excerpt larger than a block is still written (S-5)"
  verification: ["cargo test --test store"]
  risk: medium
  scope: ["src/lib.rs", "src/error.rs", "src/store/**", "Cargo.toml", "tests/**"]
  invariants: ["Payload bytes are written before the header that publishes them (release ordering)"]
  edge_cases: ["an empty non-metadata payload is rejected (S-2)", "payload length 2^30 - 1 is accepted by the header encoding, 2^30 rejected", "reopen after growth", "a file truncated to its header"]

- id: cq-core-t03
  goal: "The queue: builder, metadata, appender with document contexts, forward tailer, rolling between cycles (spec §2, A-1..A-3, T-1, T-2, T-5)"
  spec_refs: ["docs/spec/queue.md#2-the-queue", "docs/spec/queue.md#4-appender", "docs/spec/queue.md#6-tailer"]
  depends_on: [cq-core-t02]
  non_goals: ["Seeking by index (t04)", "Backward reading (t05)", "Several appenders at once (t06)"]
  acceptance:
    - "A queue built on an empty directory writes metadata.cqm; reopening it uses the recorded roll cycle and epoch even if the builder asks for another (Q-2)"
    - "write_bytes / write_text return increasing indexes per I-2 and a tailer reads them back in order"
    - "A document context publishes on commit; dropping it uncommitted leaves no excerpt and no sequence gap (A-2)"
    - "With a settable time provider, moving time to a later cycle writes an end-of-file marker into the old file and starts the new cycle at sequence 0; a tailer reads across the roll, skipping cycles with no file (A-3, S-4)"
    - "A tailer that finds nothing returns the excerpt once it is written; a reading guard rolled back leaves the tailer in place (T-1, T-5)"
    - "first_cycle, last_cycle, first_index and last_index follow Q-3 and Q-4"
  verification: ["cargo test --test queue"]
  risk: medium
  scope: ["src/**", "Cargo.toml", "tests/**"]
  invariants: ["Every excerpt a tailer returns was committed exactly once"]
  edge_cases: ["empty queue", "roll with no writes in between cycles (gap)", "reopen the queue between writes", "read-only queue on a missing directory fails"]

- id: cq-core-t04
  goal: "Tiered index and seeking: index(), move_to_index, move_to_cycle, to_start, to_end, excerpts_in_cycle, full cycle error (I-1..I-3, T-3, A-6)"
  spec_refs: ["docs/spec/queue.md#5-index", "docs/spec/queue.md#6-tailer"]
  depends_on: [cq-core-t03]
  non_goals: ["Backward reading (t05)"]
  acceptance:
    - "move_to_index lands on the exact excerpt for every index written, across cycles, using the tiered index of I-1 (lookup scans fewer than index_spacing excerpts)"
    - "move_to_index returns false for an index past the end, before the start, or in a cycle with no file"
    - "to_end then a forward read returns only excerpts written afterwards; to_start returns the first excerpt"
    - "excerpts_in_cycle counts per cycle; appending past max_messages_per_cycle with a small TEST roll cycle returns an error (A-6)"
  verification: ["cargo test --test index"]
  risk: medium
  scope: ["src/**", "tests/**"]
  invariants: ["The index survives reopening the queue", "Metadata excerpts (index blocks) never count as sequence numbers"]
  edge_cases: ["index_spacing 1 (TEST_DAILY)", "exactly index_spacing excerpts", "a cycle with one excerpt"]

- id: cq-core-t05
  goal: "Tailer direction and state: Backward and None, crossing cycles, TailerState (T-4, T-6)"
  spec_refs: ["docs/spec/queue.md#6-tailer"]
  depends_on: [cq-core-t04]
  non_goals: ["Named tailers (t07)"]
  acceptance:
    - "After to_end, backward reads return every excerpt in decreasing index order across cycles and gaps, then nothing"
    - "Direction None reads the same excerpt repeatedly"
    - "state() reports FoundInCycle, EndOfCycle, NotReachedInCycle, CycleNotFound, BeyondStartOfCycle and Uninitialised in the situations Java does"
  verification: ["cargo test --test direction"]
  risk: low
  scope: ["src/tailer.rs", "src/lib.rs", "tests/**"]
  edge_cases: ["backward from the first excerpt", "switching direction mid-stream"]

- id: cq-core-t06
  goal: "Several appenders in threads and processes, and recovery from a writer that died mid-excerpt (A-4, A-5, S-3)"
  spec_refs: ["docs/spec/queue.md#4-appender"]
  depends_on: [cq-core-t04]
  non_goals: ["Lock-free appends; a lock per queue is acceptable"]
  acceptance:
    - "8 threads appending 10_000 excerpts each produce 80_000 distinct, increasing indexes, and a concurrent tailer reads every excerpt whole, never a partial one"
    - "Two processes (the test re-executes its own binary) appending to one queue interleave without loss or corruption"
    - "A NOT_COMPLETE header left in a file is skipped by tailers and recovered by the next appender; no sequence number is consumed (A-5)"
  verification: ["cargo test --test concurrency"]
  risk: high
  scope: ["src/**", "tests/**"]
  invariants: ["Excerpts never interleave", "Indexes are unique and increase in file order"]
  edge_cases: ["roll while several appenders write", "an appender per thread on one queue object"]

- id: cq-core-t07
  goal: "Named tailers whose position persists across tailers and processes (T-7)"
  spec_refs: ["docs/spec/queue.md#6-tailer"]
  depends_on: [cq-core-t05]
  non_goals: ["Replication acknowledgement"]
  acceptance:
    - "A named tailer reads some excerpts; a new tailer with the same id, after reopening the queue, resumes at the next one"
    - "Different ids keep independent positions; an unnamed tailer is unaffected"
  verification: ["cargo test --test named_tailer"]
  risk: low
  scope: ["src/**", "tests/**"]
  edge_cases: ["an id that was never used starts at the first excerpt", "ids with path separators are rejected"]

- id: cq-core-t08
  goal: "Dump: queue.dump() and the cq-dump binary, plus a README with a usage example (D-1)"
  spec_refs: ["docs/spec/queue.md#7-tools"]
  depends_on: [cq-core-t07, cq-core-t06]
  non_goals: ["Java's ChronicleReader options beyond D-1"]
  acceptance:
    - "dump lists every excerpt with index, cycle, length, and text or hex payload; metadata only when asked"
    - "cq-dump <dir> prints the same and exits 0; a missing directory exits non-zero with a message"
    - "README.md shows building a queue, appending and tailing, and the example compiles as a doctest"
  verification: ["cargo test --test dump", "cargo test --doc"]
  risk: low
  scope: ["src/**", "README.md", "Cargo.toml", "tests/**"]
```

Note: every contract's tests are written and committed first and must fail before the implementation (the strict flow). The implementation commit may add tests but never change or delete those lines.
