# Plan: Performance follow-ups from cq-bench

**Status:** Planned (2026-12-11).

## Plan at a Glance

**Problem:** `cq-bench` (docs/plans/bench.md) found two weak spots. A random seek takes 44 µs because the tailer reopens and re-maps the cycle file on every `move_to_index`. Total append throughput falls as threads are added (2.1 M/s with 1 thread, 0.53 M/s with 4), because every appender keeps its own mapping and walks the excerpts the others wrote.

**Goal:** When this workstream is complete, seeking inside a cycle the tailer already has open costs no file open or mapping. Appenders of one queue share one writer state, and every cycle file records where its data ends, so no appender re-walks what others wrote. The README's Performance section shows the before and after numbers.

**In scope:** the tailer's store handling, a write-position hint in the store header, sharing writer state between appenders of one queue, and the README numbers.

**Out of scope:** removing the cross-process lock (it is what makes A-4 hold between processes), lock-free appends, batching APIs.

**Approach:**
1. Make the tailer keep the cycle files it has open (t01).
2. Add a write-position hint to the store header, and one shared writer per queue (t02).

**First task:** `cq-perf-t01`: the seek is the bigger gap (44 µs for an O(1) index), and the fix is local to the tailer.

## Task Contracts

```yaml
- id: cq-perf-t01
  goal: "The tailer reuses the cycle file it has open: move_to_index, move_to_cycle and to_end within its current cycle do not reopen or re-map the file"
  spec_refs: ["docs/spec/queue.md#6-tailer", "docs/plans/bench.md"]
  depends_on: []
  non_goals: ["Changing the index layout", "Caching across tailers"]
  acceptance:
    - "move_to_index into the tailer's current cycle uses the store it already has open (observable: it still works after that cycle's file is unlinked, which a reopen would not)"
    - "move_to_index into another cycle opens that cycle, and every existing tailer test still passes"
    - "cq-bench's random seek mean on the README's machine drops at least 5x, recorded in the README Performance section (before and after)"
  verification: ["cargo test --test seek_cache", "cargo test --tests"]
  risk: low
  scope: ["src/tailer.rs", "tests/**", "README.md"]
  edge_cases: ["seek into the current cycle after it was closed by a roll", "seek back into an earlier cycle and forward again"]

- id: cq-perf-t02
  goal: "A write-position hint in each store header, and one shared writer state per queue, so appenders never re-walk excerpts others wrote"
  spec_refs: ["docs/spec/queue.md#4-appender", "docs/spec/queue.md#3-excerpts-and-the-store-file"]
  depends_on: [cq-perf-t01]
  non_goals: ["Dropping the cross-process flock", "Lock-free claiming"]
  acceptance:
    - "Every store header carries a (position, sequence) write hint, updated under the write lock after each append, end-of-file and recovery; StoreFile exposes it"
    - "After appends from several appenders and processes, the hint equals the cycle's end of data and excerpt count"
    - "A stale hint (behind the data, as after a crash between publish and hint update) never produces a wrong index: appenders walk forward from it; a hint beyond the data or pointing inside an excerpt is ignored"
    - "Appenders created from one ChronicleQueue (and its clones) share one writer state and one mapping per cycle; all concurrency tests still pass"
    - "cq-bench's concurrent appender results before and after are recorded in the README Performance section"
  verification: ["cargo test --test write_hint", "cargo test --tests"]
  risk: high
  scope: ["src/appender.rs", "src/queue.rs", "src/store/**", "tests/**", "README.md"]
  invariants: ["The hint is only ever written while holding the write lock", "Indexes stay unique and increasing in file order (A-4)"]
  edge_cases: ["a file written before the hint existed (hint zero)", "roll while several appenders share the writer"]
```

Prerequisite: plan PR #10 and task PR #11 (cq-bench) are underneath this one; merge them first.
