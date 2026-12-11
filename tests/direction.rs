//! cq-core-t05: tailer direction and state (T-4, T-6).

use std::sync::Arc;

use chronicle_queue::{ChronicleQueue, RollCycle, SetTimeProvider, TailerDirection, TailerState};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn filled(dir: &std::path::Path) -> (ChronicleQueue, Vec<(u64, String)>) {
    let time = Arc::new(SetTimeProvider::new(0));
    let q = ChronicleQueue::builder(dir)
        .roll_cycle(RollCycle::TEST4_DAILY)
        .time_provider(time.clone())
        .block_size(64 * 1024)
        .build()
        .unwrap();
    let mut appender = q.create_appender().unwrap();
    let mut out = Vec::new();
    for day in [2i64, 3, 6] {
        // day 4 and 5 have no file
        time.set(day * DAY);
        for i in 0..6 {
            let text = format!("d{day}-{i}");
            out.push((appender.write_text(&text).unwrap(), text));
        }
    }
    (q, out)
}

#[test]
fn backward_from_the_end_reads_everything_in_reverse_across_cycles_and_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let (q, written) = filled(dir.path());
    let mut tailer = q.create_tailer().unwrap();
    tailer.direction(TailerDirection::Backward);
    assert_eq!(tailer.get_direction(), TailerDirection::Backward);
    tailer.to_end().unwrap();
    let mut got = Vec::new();
    loop {
        let index = tailer.index();
        match tailer.read_text().unwrap() {
            Some(text) => got.push((index, text)),
            None => break,
        }
    }
    let mut expected = written.clone();
    expected.reverse();
    assert_eq!(got, expected);
    assert_eq!(tailer.read_text().unwrap(), None, "stays before the start");
    assert_eq!(tailer.state(), TailerState::BeyondStartOfCycle);
}

#[test]
fn backward_from_a_seek_and_from_the_first_excerpt() {
    let dir = tempfile::tempdir().unwrap();
    let (q, written) = filled(dir.path());
    let mut tailer = q.create_tailer().unwrap();
    tailer.direction(TailerDirection::Backward);
    assert!(tailer.move_to_index(written[7].0).unwrap()); // d3-1
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d3-1"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d3-0"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-5"));

    assert!(tailer.move_to_index(written[0].0).unwrap());
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-0"));
    assert_eq!(tailer.read_text().unwrap(), None);
}

#[test]
fn switching_direction_mid_stream() {
    let dir = tempfile::tempdir().unwrap();
    let (q, _) = filled(dir.path());
    let mut tailer = q.create_tailer().unwrap();
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-0"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-1"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-2"));
    tailer.direction(TailerDirection::Backward);
    // The tailer points at d2-3 (the next forward excerpt); backward reads it, then goes back.
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-3"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-2"));
    tailer.direction(TailerDirection::Forward);
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-1"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-2"));
}

#[test]
fn direction_none_reads_without_moving() {
    let dir = tempfile::tempdir().unwrap();
    let (q, _) = filled(dir.path());
    let mut tailer = q.create_tailer().unwrap();
    tailer.direction(TailerDirection::None);
    for _ in 0..3 {
        assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-0"));
    }
    tailer.direction(TailerDirection::Forward);
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-0"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-1"));
}

#[test]
fn tailer_states() {
    let dir = tempfile::tempdir().unwrap();
    let (q, written) = filled(dir.path());
    let rc = RollCycle::TEST4_DAILY;
    let mut tailer = q.create_tailer().unwrap();
    assert_eq!(tailer.state(), TailerState::Uninitialised);

    assert!(tailer.read_text().unwrap().is_some());
    assert_eq!(tailer.state(), TailerState::FoundInCycle);

    assert!(!tailer.move_to_index(rc.to_index(4, 0)).unwrap());
    assert_eq!(tailer.state(), TailerState::CycleNotFound);

    assert!(!tailer.move_to_index(rc.to_index(3, 99)).unwrap());
    assert_eq!(tailer.state(), TailerState::NotReachedInCycle);

    assert!(tailer.move_to_index(written[17].0).unwrap()); // the last excerpt
    assert_eq!(tailer.state(), TailerState::FoundInCycle);
    assert!(tailer.read_text().unwrap().is_some());
    assert_eq!(tailer.read_text().unwrap(), None);
    assert_eq!(
        tailer.state(),
        TailerState::FoundInCycle,
        "waiting in the live cycle"
    );

    // A closed cycle with nothing after it yet: end of cycle.
    let mut closed = q.create_tailer().unwrap();
    assert!(closed.move_to_cycle(3).unwrap());
    while closed.cycle() == Some(3) && closed.read_text().unwrap().is_some() {}
    let empty_dir = tempfile::tempdir().unwrap();
    let empty = ChronicleQueue::builder(empty_dir.path()).build().unwrap();
    let mut t = empty.create_tailer().unwrap();
    assert_eq!(t.read_text().unwrap(), None);
    assert_eq!(t.state(), TailerState::Uninitialised);
}

#[test]
fn end_of_cycle_when_the_last_file_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = ChronicleQueue::builder(dir.path())
        .roll_cycle(RollCycle::TEST_DAILY)
        .time_provider(time.clone())
        .build()
        .unwrap();
    let mut appender = q.create_appender().unwrap();
    appender.write_text("only").unwrap();
    // Close cycle 1 by hand: an appender in cycle 3 would create a file; this one does not.
    let store_path = dir.path().join(RollCycle::TEST_DAILY.file_name(1, 0));
    let mut store = chronicle_queue::store::StoreFile::open(&store_path, 64 * 1024, true).unwrap();
    let end = store.end_of_data().unwrap();
    store.write_end_of_file(end).unwrap();
    let mut tailer = q.create_tailer().unwrap();
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("only"));
    assert_eq!(tailer.read_text().unwrap(), None);
    assert_eq!(tailer.state(), TailerState::EndOfCycle);
}
