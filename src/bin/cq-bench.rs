//! `cq-bench [--quick] [--dir DIR]`: throughput and latency of chronicle_queue, as a markdown report.
//!
//! Every measurement uses its own queue under DIR (default: a fresh temporary directory), which is
//! removed at the end. Run it with `cargo run --release --bin cq-bench`; `--quick` runs small sizes
//! (seconds, for tests), not numbers worth quoting.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use chronicle_queue::{ChronicleQueue, Result, RollCycle};

struct Sizes {
    append: [(usize, u64); 3],
    seeks: usize,
    latency: u64,
    rate_per_sec: u64,
    concurrent: u64,
}

const FULL: Sizes = Sizes {
    append: [(16, 2_000_000), (256, 2_000_000), (4096, 250_000)],
    seeks: 100_000,
    latency: 1_000_000,
    rate_per_sec: 100_000,
    concurrent: 2_000_000,
};

const QUICK: Sizes = Sizes {
    append: [(16, 20_000), (256, 20_000), (4096, 5_000)],
    seeks: 2_000,
    latency: 20_000,
    rate_per_sec: 100_000,
    concurrent: 20_000,
};

fn open(dir: &Path) -> Result<ChronicleQueue> {
    ChronicleQueue::builder(dir)
        .roll_cycle(RollCycle::FAST_DAILY)
        .build()
}

fn group(n: f64) -> String {
    let s = format!("{:.0}", n);
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

fn micros(ns: u64) -> String {
    format!("{:.2}", ns as f64 / 1000.0)
}

/// Appends `n` excerpts of `size` bytes; returns the queue's directory and the elapsed time.
fn append(dir: &Path, size: usize, n: u64) -> Result<Duration> {
    let q = open(dir)?;
    let mut appender = q.create_appender()?;
    let mut payload = vec![0x5au8; size];
    let started = Instant::now();
    for i in 0..n {
        payload[..8.min(size)].copy_from_slice(&i.to_le_bytes()[..8.min(size)]);
        appender.write_bytes(&payload)?;
    }
    Ok(started.elapsed())
}

fn bench_append(root: &Path, sizes: &Sizes, out: &mut String) -> Result<PathBuf> {
    out.push_str("## Append throughput\n\nOne appender, one thread.\n\n");
    out.push_str("| Payload | Excerpts | Excerpts/s | MB/s |\n|---|---:|---:|---:|\n");
    let mut kept = PathBuf::new();
    for &(size, n) in &sizes.append {
        let dir = root.join(format!("append-{size}"));
        let t = append(&dir, size, n)?;
        let secs = t.as_secs_f64();
        out.push_str(&format!(
            "| {size} B | {} | {} | {:.1} |\n",
            group(n as f64),
            group(n as f64 / secs),
            (n as f64 * size as f64) / secs / 1e6
        ));
        if size == 256 {
            kept = dir;
        }
    }
    out.push('\n');
    Ok(kept)
}

fn bench_read(dir: &Path, sizes: &Sizes, out: &mut String) -> Result<()> {
    let q = open(dir)?;
    let mut tailer = q.create_tailer()?;
    let started = Instant::now();
    let mut n = 0u64;
    let mut bytes = 0usize;
    while let Some(doc) = tailer.reading_document()? {
        bytes += doc.bytes().len();
        n += 1;
    }
    let secs = started.elapsed().as_secs_f64();
    out.push_str("## Read throughput\n\nOne tailer reading the 256-byte queue from the start.\n\n");
    out.push_str("| Excerpts | Excerpts/s | MB/s |\n|---:|---:|---:|\n");
    out.push_str(&format!(
        "| {} | {} | {:.1} |\n\n",
        group(n as f64),
        group(n as f64 / secs),
        bytes as f64 / secs / 1e6
    ));

    // Random seeks: move_to_index then read, over the same queue.
    let first = q.first_index()?.unwrap_or(0);
    let count = n.max(1);
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut samples = Vec::with_capacity(sizes.seeks);
    for _ in 0..sizes.seeks {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let index = first + state % count;
        let t = Instant::now();
        let found = tailer.move_to_index(index)? && tailer.reading_document()?.is_some();
        samples.push(t.elapsed().as_nanos() as u64);
        assert!(found, "index {index} exists");
    }
    samples.sort_unstable();
    let mean = samples.iter().sum::<u64>() / samples.len().max(1) as u64;
    out.push_str(&format!(
        "## Random seek\n\n`move_to_index` plus a read, at {} random indexes of the 256-byte queue (µs).\n\n",
        group(sizes.seeks as f64)
    ));
    out.push_str("| mean | p50 | p99 | max |\n|---:|---:|---:|---:|\n");
    out.push_str(&format!(
        "| {} | {} | {} | {} |\n\n",
        micros(mean),
        micros(percentile(&samples, 0.5)),
        micros(percentile(&samples, 0.99)),
        micros(*samples.last().unwrap_or(&0))
    ));
    Ok(())
}

fn bench_latency(root: &Path, sizes: &Sizes, out: &mut String) -> Result<()> {
    let dir = root.join("latency");
    let q = open(&dir)?;
    let base = Instant::now();
    let done = Arc::new(AtomicBool::new(false));
    let n = sizes.latency;
    let reader = {
        let q = q.clone();
        let done = done.clone();
        thread::spawn(move || -> Result<Vec<u64>> {
            let mut tailer = q.create_tailer()?;
            let mut samples = Vec::with_capacity(n as usize);
            while (samples.len() as u64) < n {
                match tailer.reading_document()? {
                    Some(doc) => {
                        let now = base.elapsed().as_nanos() as u64;
                        let sent =
                            u64::from_le_bytes(doc.bytes()[..8].try_into().expect("8 bytes"));
                        samples.push(now.saturating_sub(sent));
                    }
                    None if done.load(Ordering::Acquire) && samples.len() as u64 >= n => break,
                    None => std::hint::spin_loop(),
                }
            }
            Ok(samples)
        })
    };
    let mut appender = q.create_appender()?;
    let gap = Duration::from_nanos(1_000_000_000 / sizes.rate_per_sec);
    let mut payload = [0u8; 64];
    let mut next = Instant::now();
    for _ in 0..n {
        while Instant::now() < next {
            std::hint::spin_loop();
        }
        next += gap;
        payload[..8].copy_from_slice(&(base.elapsed().as_nanos() as u64).to_le_bytes());
        appender.write_bytes(&payload)?;
    }
    done.store(true, Ordering::Release);
    let samples = reader.join().expect("reader thread")?;
    let mut warm: Vec<u64> = samples[samples.len() / 10..].to_vec(); // drop the first 10% as warm-up
    warm.sort_unstable();
    out.push_str(&format!(
        "## One-way latency\n\nAn appender thread writes 64-byte excerpts at {}/s; a tailer thread polls and \
         measures from just before the write to just after the read (µs; first 10% discarded as warm-up).\n\n",
        group(sizes.rate_per_sec as f64)
    ));
    out.push_str("| p50 | p90 | p99 | p99.9 | max |\n|---:|---:|---:|---:|---:|\n");
    out.push_str(&format!(
        "| {} | {} | {} | {} | {} |\n\n",
        micros(percentile(&warm, 0.5)),
        micros(percentile(&warm, 0.9)),
        micros(percentile(&warm, 0.99)),
        micros(percentile(&warm, 0.999)),
        micros(*warm.last().unwrap_or(&0))
    ));
    Ok(())
}

fn bench_concurrent(root: &Path, sizes: &Sizes, out: &mut String) -> Result<()> {
    out.push_str(&format!(
        "## Concurrent appenders\n\n{} 64-byte excerpts in total, split across appender threads (each has its own \
         appender; they serialise on the queue's write lock).\n\n",
        group(sizes.concurrent as f64)
    ));
    out.push_str("| Threads | Excerpts/s |\n|---|---:|\n");
    for threads in [1u64, 2, 4] {
        let q = open(&root.join(format!("concurrent-{threads}")))?;
        let per = sizes.concurrent / threads;
        let started = Instant::now();
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                let q = q.clone();
                thread::spawn(move || -> Result<()> {
                    let mut appender = q.create_appender()?;
                    let payload = [7u8; 64];
                    for _ in 0..per {
                        appender.write_bytes(&payload)?;
                    }
                    Ok(())
                })
            })
            .collect();
        for h in handles {
            h.join().expect("appender thread")?;
        }
        let rate = (per * threads) as f64 / started.elapsed().as_secs_f64();
        let label = if threads == 1 {
            "1 thread".to_string()
        } else {
            format!("{threads} threads")
        };
        out.push_str(&format!("| {label} | {} |\n", group(rate)));
    }
    out.push('\n');
    Ok(())
}

fn machine() -> String {
    let cpu = std::process::Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .or_else(|| {
            std::fs::read_to_string("/proc/cpuinfo").ok().and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("model name"))
                    .and_then(|l| l.split(':').nth(1))
                    .map(|v| v.trim().to_string())
            })
        })
        .unwrap_or_else(|| "unknown CPU".into());
    let cores = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);
    format!(
        "{cpu}, {cores} logical cores, {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn run(quick: bool, root: &Path) -> Result<String> {
    let sizes = if quick { &QUICK } else { &FULL };
    let mut out = format!(
        "# cq-bench\n\nMachine: {}. Mode: {}{}. Roll cycle FAST_DAILY, block size 64 MiB, files in {}.\n\n",
        machine(),
        if quick { "quick" } else { "full" },
        if cfg!(debug_assertions) {
            " (debug build: not representative)"
        } else {
            ", release build"
        },
        root.display()
    );
    let read_dir = bench_append(root, sizes, &mut out)?;
    bench_read(&read_dir, sizes, &mut out)?;
    bench_latency(root, sizes, &mut out)?;
    bench_concurrent(root, sizes, &mut out)?;
    Ok(out)
}

fn main() -> ExitCode {
    let mut quick = false;
    let mut dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--quick" => quick = true,
            "--dir" => match args.next() {
                Some(d) => dir = Some(PathBuf::from(d)),
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    let root = dir
        .unwrap_or_else(|| std::env::temp_dir().join(format!("cq-bench-{}", std::process::id())));
    if root.exists() {
        eprintln!(
            "cq-bench: {} exists; give a directory that does not",
            root.display()
        );
        return ExitCode::FAILURE;
    }
    let result = run(quick, &root);
    let _ = std::fs::remove_dir_all(&root);
    match result {
        Ok(report) => {
            print!("{report}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cq-bench: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: cq-bench [--quick] [--dir DIR]");
    ExitCode::from(2)
}
