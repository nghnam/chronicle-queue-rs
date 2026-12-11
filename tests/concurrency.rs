//! cq-core-t06: several appenders in threads and processes, and recovery (A-4, A-5, S-3).

use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::Arc;
use std::thread;

use chronicle_queue::store::{DATA_START, StoreFile};
use chronicle_queue::{ChronicleQueue, RollCycle, SetTimeProvider};

const DAY: i64 = 24 * 60 * 60 * 1000;
const CHILD_ENV: &str = "CQ_CONCURRENCY_CHILD_DIR";

/// A payload whose integrity can be checked: "w<writer>-<n>|" then filler, then a checksum byte.
fn payload(writer: usize, n: usize) -> Vec<u8> {
    let mut p = format!("w{writer}-{n}|").into_bytes();
    p.extend(std::iter::repeat_n(b'x', (writer * 7 + n) % 50));
    let sum = p.iter().fold(0u8, |a, b| a.wrapping_add(*b));
    p.push(sum);
    p
}

fn parse(p: &[u8]) -> (usize, usize) {
    let (body, sum) = p.split_at(p.len() - 1);
    assert_eq!(
        body.iter().fold(0u8, |a, b| a.wrapping_add(*b)),
        sum[0],
        "torn excerpt"
    );
    let head = std::str::from_utf8(&body[..body.iter().position(|&b| b == b'|').unwrap()]).unwrap();
    let (w, n) = head[1..].split_once('-').unwrap();
    (w.parse().unwrap(), n.parse().unwrap())
}

fn queue(dir: &std::path::Path, time: &Arc<SetTimeProvider>) -> ChronicleQueue {
    ChronicleQueue::builder(dir)
        .roll_cycle(RollCycle::FAST_DAILY)
        .time_provider(time.clone())
        .block_size(64 * 1024)
        .build()
        .unwrap()
}

/// Reads until `total` excerpts arrived; checks each is whole, indexes increase, and every
/// writer's excerpts come in its own order.
fn read_all(q: &ChronicleQueue, total: usize) -> Vec<u64> {
    let mut tailer = q.create_tailer().unwrap();
    let mut next: HashMap<usize, usize> = HashMap::new();
    let mut indexes = Vec::with_capacity(total);
    let started = std::time::Instant::now();
    while indexes.len() < total {
        assert!(
            started.elapsed().as_secs() < 120,
            "only {} of {total} arrived",
            indexes.len()
        );
        let Some(doc) = tailer.reading_document().unwrap() else {
            thread::yield_now();
            continue;
        };
        let (w, n) = parse(doc.bytes());
        let expected = next.entry(w).or_insert(0);
        assert_eq!(n, *expected, "writer {w} out of order");
        *expected += 1;
        indexes.push(doc.index());
    }
    assert!(indexes.windows(2).all(|p| p[0] < p[1]), "indexes increase");
    indexes
}

#[test]
fn eight_threads_append_without_loss_or_tearing() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue(dir.path(), &time);
    let reader = {
        let q = q.clone();
        thread::spawn(move || read_all(&q, 80_000))
    };
    let writers: Vec<_> = (0..8)
        .map(|w| {
            let q = q.clone();
            thread::spawn(move || {
                let mut appender = q.create_appender().unwrap();
                (0..10_000)
                    .map(|n| appender.write_bytes(&payload(w, n)).unwrap())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut all: Vec<u64> = writers
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    all.sort_unstable();
    let unique: HashSet<_> = all.iter().copied().collect();
    assert_eq!(unique.len(), 80_000, "every index is unique");
    assert_eq!(
        reader.join().unwrap(),
        all,
        "the tailer saw exactly what was written"
    );
    assert_eq!(q.excerpts_in_cycle(1).unwrap(), 80_000);
}

/// Run by `two_processes_append_to_one_queue` in a child process; a no-op otherwise.
#[test]
fn child_writer() {
    let Ok(dir) = std::env::var(CHILD_ENV) else {
        return;
    };
    let writer: usize = std::env::var("CQ_WRITER").unwrap().parse().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let mut appender = queue(dir.as_ref(), &time).create_appender().unwrap();
    for n in 0..5_000 {
        appender.write_bytes(&payload(writer, n)).unwrap();
    }
}

#[test]
fn two_processes_append_to_one_queue() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue(dir.path(), &time);
    let exe = std::env::current_exe().unwrap();
    let children: Vec<_> = (0..2)
        .map(|w| {
            Command::new(&exe)
                .args(["--exact", "child_writer", "--test-threads", "1"])
                .env(CHILD_ENV, dir.path())
                .env("CQ_WRITER", w.to_string())
                .spawn()
                .unwrap()
        })
        .collect();
    let indexes = read_all(&q, 10_000);
    for mut c in children {
        assert!(c.wait().unwrap().success());
    }
    assert_eq!(indexes.len(), 10_000);
    assert_eq!(q.excerpts_in_cycle(1).unwrap(), 10_000);
}

#[test]
fn an_abandoned_incomplete_excerpt_is_recovered_by_the_next_appender() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue(dir.path(), &time);
    let rc = RollCycle::FAST_DAILY;
    q.create_appender().unwrap().write_text("before").unwrap();

    // A writer claims the next excerpt and dies before publishing it.
    let path = dir.path().join(rc.file_name(1, 0));
    let mut store = StoreFile::open(&path, 64 * 1024, true).unwrap();
    let (end, _) = store.scan_from(DATA_START).unwrap();
    store.claim(end, 11, false).unwrap();
    store.write_payload(end, b"half-writte").unwrap();
    drop(store);

    let mut tailer = q.create_tailer().unwrap();
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("before"));
    assert_eq!(
        tailer.read_text().unwrap(),
        None,
        "the incomplete excerpt is never returned"
    );

    let index = q.create_appender().unwrap().write_text("after").unwrap();
    assert_eq!(
        index,
        rc.to_index(1, 1),
        "the lost excerpt consumed no sequence number"
    );
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("after"));
    assert_eq!(q.excerpts_in_cycle(1).unwrap(), 2);
    let mut again = q.create_tailer().unwrap();
    assert!(again.move_to_index(index).unwrap());
    assert_eq!(again.read_text().unwrap().as_deref(), Some("after"));
}

#[test]
fn appenders_keep_order_while_the_queue_rolls() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue(dir.path(), &time);
    let writers: Vec<_> = (0..4)
        .map(|w| {
            let q = q.clone();
            let time = time.clone();
            thread::spawn(move || {
                let mut appender = q.create_appender().unwrap();
                for n in 0..2_000 {
                    if w == 0 && n % 500 == 499 {
                        time.advance(DAY);
                    }
                    appender.write_bytes(&payload(w, n)).unwrap();
                }
            })
        })
        .collect();
    for h in writers {
        h.join().unwrap();
    }
    read_all(&q, 8_000);
    assert!(q.last_cycle().unwrap().unwrap() >= 4);
}
