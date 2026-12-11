# chronicle-queue-rs

A Rust port of Chronicle Queue's semantics (append-only, memory-mapped, rolling persisted queue). The specification is `docs/spec/queue.md`; every rule has an id (RC-, Q-, S-, A-, I-, T-, D-). Cite the ids in tests and doc comments.

## Map

- `src/roll_cycle.rs`, `src/time.rs`: roll cycles, index arithmetic, file names, time providers (spec §1).
- `src/store/`: one cycle file: header words, excerpts, end of file, growth, index (spec §3, §5). A review_required zone.
- `src/queue.rs`, `src/appender.rs`, `src/tailer.rs`: the public API (spec §2, §4, §6).
- `tests/`: one integration test file per area; every task adds new tests there.
- `docs/plans/`: task contracts. `docs/spec/`: the spec (protected: agents never edit it).

## Rules

- `cargo fmt`, `cargo clippy --all-targets` clean (clippy is a ratchet: no new warnings), `cargo test`.
- No `unwrap()` on I/O in library code: return `chronicle_queue::Error`.
- Unsafe code only in `src/store/`, each block with a `// SAFETY:` comment.
- Unknown Java behaviour: say so in the PR; do not invent semantics. The spec wins over Java where they differ.

## Lessons the gates now enforce (from `.factory/knowledge/failures.yaml`)

- **F-001:** before the test commit, run `cargo fmt` and `cargo clippy --all-targets` on the new tests (stub the API so they compile). The acceptance lock tolerates a formatter re-wrapping locked lines, never a changed or commented-out line.
- **F-003:** test every parameter a contract names at a non-default value too (an epoch other than 0, a roll cycle other than the default), not only the default.
- **F-004:** a file another process may open must appear whole: build it under a temporary name, then link or rename it into place. Concurrency tests must pass 10 runs in a row in release (the unit_tests gate runs them).
- **Performance:** the `bench` gate fails a metric that regresses more than 30%. `src/bin/cq-bench.rs` is protected: the benchmark is an evaluator, so a task cannot change what it measures.

<!-- factory:begin -->
## Software factory

This repository uses the [software factory](https://github.com/PaddyMc/software-factory). `factory run <plan>` takes each task contract in a plan to its own pull request: planner → builder → reviewer → verifier agents work in a sandboxed worktree, and a PR is opened only when every gate passes. Without `land:`, merging the PR is the human approval.

- **Work** is a task contract (8-key fenced YAML) in the plans that `.factory/config.yaml` points at. Write plans with `/plan-workstream` (Codex: `$plan-workstream`) and check them with `factory validate-plan`.
- **State** lives on each maintainer's local board, never in the plans: `factory sync`, `factory status [--refresh]`, `factory top`, `factory web`, `factory show <task>`.
- **Review** a factory PR with `/review-task <task>` (Codex: `$review-task <task>`). The `factory-ops` skill answers questions about operating the factory.
- **Land** with `factory land` when `land:` is configured: it merges ready PRs into the trunk while the trunk is green. `factory promote` opens the promotion PR into the release branch, and merging that promotion PR is the human approval.
- **Merge** stacked PRs bottom-up, and run `factory status --refresh` after each merge.
- Agents never commit to your checkout, push, merge, or see secrets.
- **Control plane**: agents never change `.factory/**` or the files a gate runs. `factory policies` shows the protected paths, risk zones, ratchet baselines and model routing; `factory retrospect` turns repeated agent failures into proposed gates, and only a human applies them.
<!-- factory:end -->
