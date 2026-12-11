//! cq-core-t03: the queue, appender, document contexts, forward tailer and rolling (spec §2, §4, §6).

use std::io::Write;
use std::sync::Arc;

use chronicle_queue::{ChronicleQueue, Error, RollCycle, SetTimeProvider};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn queue_at(dir: &std::path::Path, time: &Arc<SetTimeProvider>) -> ChronicleQueue {
    ChronicleQueue::builder(dir)
        .roll_cycle(RollCycle::FAST_DAILY)
        .time_provider(time.clone())
        .block_size(64 * 1024)
        .build()
        .unwrap()
}

#[test]
fn appended_excerpts_are_read_back_in_order_with_their_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(20_798 * DAY));
    let q = queue_at(dir.path(), &time);
    assert!(dir.path().join("metadata.cqm").is_file());
    let mut appender = q.create_appender().unwrap();
    let rc = RollCycle::FAST_DAILY;
    assert_eq!(appender.last_index_appended(), None);
    let i0 = appender.write_text("hello").unwrap();
    let i1 = appender.write_bytes(b"\x00\x01binary").unwrap();
    let i2 = appender.write_text("world").unwrap();
    assert_eq!(i0, rc.to_index(20_798, 0));
    assert_eq!((i1, i2), (i0 + 1, i0 + 2));
    assert_eq!(appender.last_index_appended(), Some(i2));
    assert!(dir.path().join("20261211F.cqr").is_file());

    let mut tailer = q.create_tailer().unwrap();
    assert_eq!(tailer.index(), i0);
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("hello"));
    assert_eq!(tailer.index(), i1);
    assert_eq!(
        tailer.read_bytes().unwrap(),
        Some(b"\x00\x01binary".to_vec())
    );
    let doc = tailer.reading_document().unwrap().unwrap();
    assert_eq!((doc.index(), doc.bytes()), (i2, &b"world"[..]));
    drop(doc);
    assert_eq!(tailer.read_bytes().unwrap(), None);
}

#[test]
fn an_empty_payload_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue_at(dir.path(), &time);
    let mut appender = q.create_appender().unwrap();
    assert!(matches!(
        appender.write_bytes(b""),
        Err(Error::InvalidArgument(_))
    ));
    assert_eq!(appender.last_index_appended(), None);
    assert_eq!(q.last_index().unwrap(), None);
}

#[test]
fn reopening_uses_the_recorded_roll_cycle_and_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(3 * DAY));
    {
        let q = ChronicleQueue::builder(dir.path())
            .roll_cycle(RollCycle::TEST_HOURLY)
            .epoch(1000)
            .time_provider(time.clone())
            .build()
            .unwrap();
        q.create_appender().unwrap().write_text("one").unwrap();
    }
    let q = ChronicleQueue::builder(dir.path())
        .roll_cycle(RollCycle::DAILY)
        .epoch(0)
        .time_provider(time.clone())
        .build()
        .unwrap();
    assert_eq!(q.roll_cycle().name(), "TEST_HOURLY");
    assert_eq!(q.epoch(), 1000);
    let mut tailer = q.create_tailer().unwrap();
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("one"));

    std::fs::write(dir.path().join("metadata.cqm"), "format=99\n").unwrap();
    assert!(ChronicleQueue::builder(dir.path()).build().is_err());
}

#[test]
fn a_document_context_publishes_on_commit_only() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue_at(dir.path(), &time);
    let mut appender = q.create_appender().unwrap();
    {
        let mut doc = appender.writing_document().unwrap();
        doc.write_all(b"never").unwrap();
        // dropped without commit
    }
    {
        let mut doc = appender.writing_document().unwrap();
        doc.write_all(b"also never").unwrap();
        doc.rollback();
    }
    let empty = appender.writing_document().unwrap().commit().unwrap();
    assert_eq!(empty, None, "an empty document publishes nothing");
    let mut doc = appender.writing_document().unwrap();
    doc.write_all(b"kept ").unwrap();
    doc.write_all(b"in two writes").unwrap();
    let index = doc.commit().unwrap().unwrap();
    assert_eq!(
        index,
        RollCycle::FAST_DAILY.to_index(1, 0),
        "no sequence gap"
    );
    let next = appender.write_text("next").unwrap();
    assert_eq!(next, index + 1);

    let mut tailer = q.create_tailer().unwrap();
    assert_eq!(
        tailer.read_text().unwrap().as_deref(),
        Some("kept in two writes")
    );
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("next"));
    assert_eq!(tailer.read_text().unwrap(), None);
}

#[test]
fn the_queue_rolls_to_a_new_cycle_and_tailers_follow_across_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(10 * DAY));
    let q = queue_at(dir.path(), &time);
    let rc = RollCycle::FAST_DAILY;
    let mut appender = q.create_appender().unwrap();
    appender.write_text("day10-a").unwrap();
    appender.write_text("day10-b").unwrap();
    time.set(11 * DAY + 5);
    assert_eq!(appender.write_text("day11").unwrap(), rc.to_index(11, 0));
    time.set(14 * DAY); // days 12 and 13 have no file
    assert_eq!(appender.write_text("day14").unwrap(), rc.to_index(14, 0));
    assert_eq!(appender.cycle(), Some(14));

    let mut tailer = q.create_tailer().unwrap();
    let mut got = Vec::new();
    while let Some(text) = tailer.read_text().unwrap() {
        got.push((text, tailer.cycle()));
    }
    assert_eq!(
        got,
        vec![
            ("day10-a".to_string(), Some(10)),
            ("day10-b".to_string(), Some(10)),
            ("day11".to_string(), Some(11)),
            ("day14".to_string(), Some(14)),
        ]
    );
    assert_eq!(
        (q.first_cycle().unwrap(), q.last_cycle().unwrap()),
        (Some(10), Some(14))
    );
    assert_eq!(q.first_index().unwrap(), Some(rc.to_index(10, 0)));
    assert_eq!(q.last_index().unwrap(), Some(rc.to_index(14, 0)));
}

#[test]
fn a_new_appender_on_a_later_day_closes_the_old_cycle() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(10 * DAY));
    {
        let q = queue_at(dir.path(), &time);
        q.create_appender().unwrap().write_text("old").unwrap();
    }
    time.set(12 * DAY);
    let q = queue_at(dir.path(), &time);
    let mut tailer = q.create_tailer().unwrap();
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("old"));
    assert_eq!(tailer.read_text().unwrap(), None);
    q.create_appender().unwrap().write_text("new").unwrap();
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("new"));
}

#[test]
fn a_tailer_returns_an_excerpt_once_it_is_written_and_rollback_keeps_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue_at(dir.path(), &time);
    let mut tailer = q.create_tailer().unwrap();
    assert_eq!(tailer.read_text().unwrap(), None, "empty queue");
    let mut appender = q.create_appender().unwrap();
    appender.write_text("first").unwrap();
    appender.write_text("second").unwrap();

    let doc = tailer.reading_document().unwrap().unwrap();
    assert_eq!(doc.bytes(), b"first");
    doc.rollback();
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("first"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("second"));
    assert_eq!(tailer.read_text().unwrap(), None);
    appender.write_text("third").unwrap();
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("third"));
}

#[test]
fn an_empty_queue_has_no_cycles_or_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue_at(dir.path(), &time);
    assert_eq!(q.first_cycle().unwrap(), None);
    assert_eq!(q.last_cycle().unwrap(), None);
    assert_eq!(q.first_index().unwrap(), None);
    assert_eq!(q.last_index().unwrap(), None);
}

#[test]
fn a_read_only_queue_needs_an_existing_directory_and_cannot_append() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("nope");
    assert!(
        ChronicleQueue::builder(&missing)
            .read_only(true)
            .build()
            .is_err()
    );
    assert!(!missing.exists());

    let time = Arc::new(SetTimeProvider::new(DAY));
    queue_at(dir.path(), &time)
        .create_appender()
        .unwrap()
        .write_text("x")
        .unwrap();
    let ro = ChronicleQueue::builder(dir.path())
        .read_only(true)
        .time_provider(time.clone())
        .build()
        .unwrap();
    assert!(ro.create_appender().is_err());
    assert_eq!(
        ro.create_tailer().unwrap().read_text().unwrap().as_deref(),
        Some("x")
    );
}
