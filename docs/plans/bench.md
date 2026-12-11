# Plan: Benchmarks

**Status:** Planned (2026-12-11).

## Plan at a Glance

**Problem:** Nobody knows how fast chronicle-queue-rs is. The README makes no performance claim, and there is no repeatable way to measure one.

**Goal:** When this workstream is complete, `cargo run --release --bin cq-bench` measures the queue's throughput and latency on any machine and prints a markdown report, and the README shows one run's numbers with the hardware they came from.

**In scope:** appending (several payload sizes), reading, one-way latency between threads, random seeks by index, appenders in several threads.

**Out of scope:** comparing with Java Chronicle Queue (that needs a JVM harness), tuning the implementation, CI performance gates.

**Approach:**
1. A benchmark binary with a `--quick` mode that a test can run in seconds.
2. One full run on a named machine, recorded in the README with how to reproduce it.

**First task:** `cq-bench-t01`, the only one.

## Task Contracts

```yaml
- id: cq-bench-t01
  goal: "A cq-bench binary measuring throughput and latency, and a README performance section from one full run"
  spec_refs: ["README.md"]
  depends_on: []
  non_goals: ["Changing library code to make numbers better", "Comparing with Java", "Performance gates in CI"]
  acceptance:
    - "cq-bench reports append throughput (excerpts/s and MB/s) for 16, 256 and 4096-byte payloads"
    - "cq-bench reports sequential read throughput and random move_to_index + read latency"
    - "cq-bench reports one-way latency (p50, p90, p99, p99.9, max) from an appender thread to a tailer thread polling the queue"
    - "cq-bench reports total append throughput with 1, 2 and 4 appender threads"
    - "cq-bench prints a markdown report with the machine and parameters; --quick finishes in seconds and a test runs it"
    - "README.md has a Performance section with one full release run's report, the machine, the date and how to reproduce it"
  verification: ["cargo test --test bench_cli"]
  risk: low
  scope: ["src/bin/cq-bench.rs", "tests/**", "README.md", "Cargo.toml"]
  edge_cases: ["the benchmark queue lives in a temporary directory and is removed afterwards", "latency samples taken after a warm-up"]
```
