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

const METRICS: [&str; 9] = [
    "append_16_per_sec",
    "append_256_per_sec",
    "append_4096_per_sec",
    "read_per_sec",
    "seek_mean_us",
    "latency_p50_us",
    "concurrent_1_per_sec",
    "concurrent_2_per_sec",
    "concurrent_4_per_sec",
];

#[test]
fn metrics_mode_prints_only_name_value_lines() {
    let out = Command::new(env!("CARGO_BIN_EXE_cq-bench"))
        .args(["--quick", "--metrics"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let mut names = Vec::new();
    for line in text.lines() {
        let (name, value) = line
            .split_once(' ')
            .unwrap_or_else(|| panic!("not `name value`: {line:?}"));
        let value: f64 = value
            .parse()
            .unwrap_or_else(|_| panic!("not a number: {line:?}"));
        assert!(value > 0.0, "{line}");
        names.push(name.to_string());
    }
    assert_eq!(names, METRICS, "exactly the stable metrics, in order");
}

#[test]
fn gate_size_combines_with_metrics_but_not_with_quick() {
    let both = Command::new(env!("CARGO_BIN_EXE_cq-bench"))
        .args(["--quick", "--gate"])
        .output()
        .unwrap();
    assert!(!both.status.success());
    assert!(String::from_utf8_lossy(&both.stderr).contains("usage"));

    let started = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_cq-bench"))
        .args(["--gate", "--metrics"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(started.elapsed() < Duration::from_secs(120));
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().lines().count(),
        METRICS.len()
    );
}
