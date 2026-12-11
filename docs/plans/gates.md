# Plan: Gates from the retrospective

**Status:** Planned (2026-12-11).

## Plan at a Glance

**Problem:** The retrospective found two things no gate catches here: a performance regression (the README numbers can silently get worse) and a race that fails one run in fifteen (F-004 passed every gate for weeks).

**Goal:** When this workstream is complete, every task's gates fail if a benchmark metric regresses past a tolerance, or if the concurrency tests fail in any of several release runs.

**In scope:** a machine-readable metrics mode for `cq-bench` (this plan's task), then a control-plane change by the maintainer: the `bench` and stress gates, the bench baseline, and the retrospective's rules in AGENTS.md.

**Out of scope:** tuning the implementation; CI.

**Approach:**
1. `cq-bench --metrics` prints `name value` lines that sf-muse's bench ratchet reads, at a size that takes seconds (`--gate`).
2. A separate control-plane PR turns on the gates and records the baseline. Only the maintainer changes `.factory/`.

**First task:** `cq-gates-t01`.

## Task Contracts

```yaml
- id: cq-gates-t01
  goal: "cq-bench --metrics prints the stable benchmark numbers as `name value` lines, and --gate runs a size that takes seconds"
  spec_refs: ["docs/plans/bench.md"]
  depends_on: []
  non_goals: ["Changing what is measured", "Changing library code", "Touching .factory/ (the control-plane PR does)"]
  acceptance:
    - "--metrics prints only `name value` lines: append_16_per_sec, append_256_per_sec, append_4096_per_sec, read_per_sec, seek_mean_us, latency_p50_us, concurrent_1_per_sec, concurrent_2_per_sec, concurrent_4_per_sec, all positive"
    - "--gate selects sizes between --quick and the full run, and combines with --metrics; --quick and --gate together are refused"
    - "The markdown report without --metrics is unchanged"
  verification: ["cargo test --test bench_cli"]
  risk: low
  scope: ["src/bin/cq-bench.rs", "tests/**", "README.md"]
  edge_cases: ["noisy tails (p99, max) stay out of --metrics so a gate on them does not flap"]
```

After this task merges, a control-plane PR (by hand, not a factory task) adds `bench:` and a stress run of the concurrency tests to `.factory/config.yaml`, records `.factory/baseline/bench-queue.json`, and writes F-001, F-003 and F-004's preventions into AGENTS.md.
