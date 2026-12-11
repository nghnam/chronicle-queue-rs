//! cq-perf-t02: the write-position hint and the shared writer.

use std::sync::Arc;

use chronicle_queue::store::{DATA_START, StoreFile};
use chronicle_queue::{ChronicleQueue, RollCycle, SetTimeProvider};

const DAY: i64 = 24 * 60 * 60 * 1000;
const BLOCK: u64 = 64 * 1024;

fn open(dir: &std::path::Path, time: &Arc<SetTimeProvider>) -> ChronicleQueue {
    ChronicleQueue::builder(dir)
        .roll_cycle(RollCycle::TEST4_DAILY)
        .time_provider(time.clone())
        .block_size(BLOCK)
        .build()
        .unwrap()
}

fn cycle_file(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join(RollCycle::TEST4_DAILY.file_name(1, 0))
}

#[test]
fn the_hint_tracks_the_end_of_data_whoever_writes() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q1 = open(dir.path(), &time);
    let q2 = open(dir.path(), &time); // another open of the directory, as another process
    let mut a = q1.create_appender().unwrap();
    let mut b = q2.create_appender().unwrap();
    for i in 0..37 {
        a.write_text(&format!("a{i}")).unwrap();
        if i % 3 == 0 {
            b.write_text(&format!("b{i}")).unwrap();
        }
    }
    let mut store = StoreFile::open(cycle_file(dir.path()), BLOCK, false).unwrap();
    let end = store.end_of_data().unwrap();
    assert_eq!(store.write_hint(), (end, q1.excerpts_in_cycle(1).unwrap()));
    assert_eq!(q1.excerpts_in_cycle(1).unwrap(), 37 + 13);
}

#[test]
fn a_stale_or_bogus_hint_never_gives_a_wrong_index() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let rc = RollCycle::TEST4_DAILY;
    let mut written = 0u64;
    {
        let q = open(dir.path(), &time);
        let mut a = q.create_appender().unwrap();
        for i in 0..21 {
            a.write_text(&format!("m{i}")).unwrap();
            written += 1;
        }
    }
    let (end, _) = StoreFile::open(cycle_file(dir.path()), BLOCK, false)
        .unwrap()
        .write_hint();
    for (pos, seq) in [
        (0, 0),                 // a file from before hints existed
        (DATA_START, 0),        // stale: behind the data
        (end - 8, written - 1), // stale by one excerpt (a crash between publish and hint)
        (end + 4096, written),  // beyond the data
        (end - 4, written),     // inside the last excerpt
        (end, written + 5),     // the right place with a wrong sequence
    ] {
        let mut store = StoreFile::open(cycle_file(dir.path()), BLOCK, true).unwrap();
        store.set_write_hint(pos, seq).unwrap();
        drop(store);
        let q = open(dir.path(), &time);
        let index = q.create_appender().unwrap().write_text("next").unwrap();
        assert_eq!(index, rc.to_index(1, written), "hint ({pos}, {seq})");
        written += 1;
        let mut t = q.create_tailer().unwrap();
        assert!(t.move_to_index(index).unwrap());
        assert_eq!(t.read_text().unwrap().as_deref(), Some("next"));
    }
    assert_eq!(
        open(dir.path(), &time).excerpts_in_cycle(1).unwrap(),
        written
    );
}

#[test]
fn appenders_of_one_queue_share_one_writer() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = open(dir.path(), &time);
    let clone = q.clone();
    let mut a = q.create_appender().unwrap();
    let mut b = clone.create_appender().unwrap();
    let first = a.write_text("from a").unwrap();
    // With a shared writer (one mapping), b keeps writing to the file a opened even after it is
    // unlinked; an appender with its own state would create a fresh file and restart at 0.
    std::fs::remove_file(cycle_file(dir.path())).unwrap();
    assert_eq!(b.write_text("from b").unwrap(), first + 1);
    assert_eq!(a.write_text("a again").unwrap(), first + 2);
    assert_eq!(a.last_index_appended(), Some(first + 2));
    assert_eq!(b.last_index_appended(), Some(first + 1));
    assert_eq!((a.cycle(), b.cycle()), (Some(1), Some(1)));
}

#[test]
fn a_cycle_file_is_never_visible_half_created() {
    let dir = tempfile::tempdir().unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watcher = {
        let (dir, stop) = (dir.path().to_path_buf(), stop.clone());
        std::thread::spawn(move || {
            let mut opened = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                    let name = entry.file_name().into_string().unwrap();
                    if name.ends_with(".cqr") && !name.starts_with('.') {
                        match StoreFile::open(entry.path(), BLOCK, false) {
                            Ok(_) => opened += 1,
                            Err(chronicle_queue::Error::Io(_)) => {} // removed in between
                            Err(e) => panic!("{name}: {e}"),
                        }
                    }
                }
            }
            opened
        })
    };
    for cycle in 0..300 {
        let path = dir.path().join(RollCycle::TEST4_DAILY.file_name(cycle, 0));
        drop(StoreFile::create(&path, cycle, BLOCK).unwrap());
        assert!(StoreFile::create(&path, cycle, BLOCK).is_err(), "exists");
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(watcher.join().unwrap() > 0);
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "no temporary files left behind");
}
