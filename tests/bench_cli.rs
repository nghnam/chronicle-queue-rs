//! cq-bench-t01: the cq-bench binary runs quickly in --quick mode and reports every measurement.

use std::process::Command;
use std::time::{Duration, Instant};

fn number_after(line: &str, column: usize) -> f64 {
    let cell = line
        .split('|')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .nth(column)
        .unwrap();
    cell.replace(',', "")
        .parse()
        .unwrap_or_else(|_| panic!("not a number: {cell:?} in {line}"))
}

#[test]
fn quick_mode_reports_every_measurement_as_markdown() {
    let dir = tempfile::tempdir().unwrap();
    let queue_dir = dir.path().join("bench-queue");
    let started = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_cq-bench"))
        .arg("--quick")
        .arg("--dir")
        .arg(&queue_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "--quick took {:?}",
        started.elapsed()
    );
    let report = String::from_utf8(out.stdout).unwrap();

    for heading in [
        "## Append throughput",
        "## Read throughput",
        "## Random seek",
        "## One-way latency",
        "## Concurrent appenders",
    ] {
        assert!(report.contains(heading), "missing {heading}\n{report}");
    }
    assert!(
        report.contains("Machine:") && report.contains("quick"),
        "{report}"
    );

    let rows = |prefix: &str| -> Vec<&str> {
        report
            .lines()
            .filter(|l| l.starts_with(&format!("| {prefix}")))
            .collect()
    };
    for size in ["16 B", "256 B", "4096 B"] {
        let row = rows(size);
        assert_eq!(row.len(), 1, "append row for {size}\n{report}");
        assert!(number_after(row[0], 2) > 0.0, "excerpts/s for {size}");
        assert!(number_after(row[0], 3) > 0.0, "MB/s for {size}");
    }
    for threads in ["1 thread", "2 threads", "4 threads"] {
        assert_eq!(
            rows(threads).len(),
            1,
            "concurrent row for {threads}\n{report}"
        );
    }
    let latency = report
        .lines()
        .find(|l| l.starts_with("| p50"))
        .unwrap_or_else(|| panic!("no latency table\n{report}"));
    assert!(
        latency.contains("p99.9") && latency.contains("max"),
        "{latency}"
    );

    assert!(
        !queue_dir.exists(),
        "the benchmark queue is removed afterwards"
    );
}

#[test]
fn unknown_arguments_are_refused() {
    let out = Command::new(env!("CARGO_BIN_EXE_cq-bench"))
        .arg("--nope")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("usage"));
}
