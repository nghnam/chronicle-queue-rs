//! cq-perf-t01: the tailer reuses the cycle file it has open.

use std::sync::Arc;

use chronicle_queue::{ChronicleQueue, RollCycle, SetTimeProvider};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn setup(dir: &std::path::Path) -> (ChronicleQueue, Arc<SetTimeProvider>) {
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = ChronicleQueue::builder(dir)
        .roll_cycle(RollCycle::TEST4_DAILY)
        .time_provider(time.clone())
        .build()
        .unwrap();
    (q, time)
}

fn write(q: &ChronicleQueue, prefix: &str, n: u64) -> Vec<u64> {
    let mut a = q.create_appender().unwrap();
    (0..n)
        .map(|i| a.write_text(&format!("{prefix}{i}")).unwrap())
        .collect()
}

#[test]
fn seeking_inside_the_open_cycle_does_not_reopen_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let (q, _) = setup(dir.path());
    let idx = write(&q, "m", 50);
    let mut tailer = q.create_tailer().unwrap();
    assert!(tailer.move_to_index(idx[10]).unwrap());
    std::fs::remove_file(dir.path().join(RollCycle::TEST4_DAILY.file_name(1, 0))).unwrap();
    // The open mapping outlives the unlinked file; a reopen would fail.
    assert!(tailer.move_to_index(idx[40]).unwrap());
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("m40"));
    assert!(tailer.move_to_index(idx[3]).unwrap());
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("m3"));
    assert!(tailer.move_to_cycle(1).unwrap());
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("m0"));
}

#[test]
fn seeking_between_cycles_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let (q, time) = setup(dir.path());
    let first = write(&q, "a", 20);
    time.set(2 * DAY);
    let second = write(&q, "b", 20);
    let mut tailer = q.create_tailer().unwrap();
    for _ in 0..3 {
        assert!(tailer.move_to_index(second[7]).unwrap());
        assert_eq!(tailer.read_text().unwrap().as_deref(), Some("b7"));
        assert!(tailer.move_to_index(first[13]).unwrap());
        assert_eq!(tailer.read_text().unwrap().as_deref(), Some("a13"));
    }
    assert_eq!(tailer.cycle(), Some(1));
}

#[test]
fn seeking_inside_a_cycle_closed_by_a_roll() {
    let dir = tempfile::tempdir().unwrap();
    let (q, time) = setup(dir.path());
    let first = write(&q, "a", 10);
    let mut tailer = q.create_tailer().unwrap();
    assert!(tailer.move_to_index(first[2]).unwrap());
    time.set(2 * DAY);
    write(&q, "b", 1); // closes cycle 1 with an end-of-file marker
    assert!(tailer.move_to_index(first[9]).unwrap());
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("a9"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("b0"));
}
