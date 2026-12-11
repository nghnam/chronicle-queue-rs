//! cq-core-t07: named tailers whose position persists (T-7).

use std::sync::Arc;

use chronicle_queue::{ChronicleQueue, Error, RollCycle, SetTimeProvider};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn queue(dir: &std::path::Path, time: &Arc<SetTimeProvider>) -> ChronicleQueue {
    ChronicleQueue::builder(dir)
        .roll_cycle(RollCycle::TEST_DAILY)
        .time_provider(time.clone())
        .block_size(64 * 1024)
        .build()
        .unwrap()
}

fn write(q: &ChronicleQueue, texts: &[&str]) {
    let mut a = q.create_appender().unwrap();
    for t in texts {
        a.write_text(t).unwrap();
    }
}

#[test]
fn a_named_tailer_resumes_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    {
        let q = queue(dir.path(), &time);
        write(&q, &["a", "b", "c", "d"]);
        let mut t = q.create_tailer_named("billing").unwrap();
        assert_eq!(t.read_text().unwrap().as_deref(), Some("a"));
        assert_eq!(t.read_text().unwrap().as_deref(), Some("b"));
    }
    let q = queue(dir.path(), &time);
    let mut t = q.create_tailer_named("billing").unwrap();
    assert_eq!(t.read_text().unwrap().as_deref(), Some("c"));
    // A rolled-back read is not remembered.
    let doc = t.reading_document().unwrap().unwrap();
    assert_eq!(doc.bytes(), b"d");
    doc.rollback();
    let mut again = q.create_tailer_named("billing").unwrap();
    assert_eq!(again.read_text().unwrap().as_deref(), Some("d"));
}

#[test]
fn a_named_tailer_at_the_end_picks_up_later_excerpts_and_rolls() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue(dir.path(), &time);
    write(&q, &["one"]);
    {
        let mut t = q.create_tailer_named("tail").unwrap();
        assert_eq!(t.read_text().unwrap().as_deref(), Some("one"));
        assert_eq!(t.read_text().unwrap(), None);
    }
    write(&q, &["two"]);
    time.set(3 * DAY);
    write(&q, &["three"]);
    let mut t = q.create_tailer_named("tail").unwrap();
    assert_eq!(t.read_text().unwrap().as_deref(), Some("two"));
    assert_eq!(t.read_text().unwrap().as_deref(), Some("three"));
    let mut t = q.create_tailer_named("tail").unwrap();
    assert_eq!(t.read_text().unwrap(), None);
}

#[test]
fn ids_are_independent_and_unnamed_tailers_unaffected() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue(dir.path(), &time);
    write(&q, &["x", "y", "z"]);
    let mut a = q.create_tailer_named("a").unwrap();
    a.read_text().unwrap();
    a.read_text().unwrap();
    let mut b = q.create_tailer_named("b").unwrap();
    assert_eq!(
        b.read_text().unwrap().as_deref(),
        Some("x"),
        "a fresh id starts at the first excerpt"
    );
    assert_eq!(
        q.create_tailer().unwrap().read_text().unwrap().as_deref(),
        Some("x")
    );
    assert_eq!(
        q.create_tailer_named("a")
            .unwrap()
            .read_text()
            .unwrap()
            .as_deref(),
        Some("z")
    );
}

#[test]
fn a_named_tailer_position_is_shared_with_another_process_view() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q1 = queue(dir.path(), &time);
    let q2 = queue(dir.path(), &time); // a second open of the directory, as another process would
    write(&q1, &["p", "q"]);
    let mut t1 = q1.create_tailer_named("shared").unwrap();
    assert_eq!(t1.read_text().unwrap().as_deref(), Some("p"));
    let mut t2 = q2.create_tailer_named("shared").unwrap();
    assert_eq!(t2.read_text().unwrap().as_deref(), Some("q"));
}

#[test]
fn bad_ids_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let q = queue(dir.path(), &time);
    for bad in ["", "../escape", "a/b", "a\\b", ".hidden", "sp ace"] {
        assert!(
            matches!(q.create_tailer_named(bad), Err(Error::InvalidArgument(_))),
            "{bad:?}"
        );
    }
    assert!(q.create_tailer_named("ok-id_1.v2").is_ok());
}
