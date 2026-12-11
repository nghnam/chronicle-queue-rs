//! cq-core-t04: the tiered index and seeking (spec §5, T-3, A-6).

use std::sync::Arc;

use chronicle_queue::{ChronicleQueue, Error, RollCycle, SetTimeProvider};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn queue(dir: &std::path::Path, rc: RollCycle, time: &Arc<SetTimeProvider>) -> ChronicleQueue {
    ChronicleQueue::builder(dir)
        .roll_cycle(rc)
        .time_provider(time.clone())
        .block_size(64 * 1024)
        .build()
        .unwrap()
}

/// Writes `per_day` excerpts on each of `days`, returning (index, text) of each.
fn fill(
    q: &ChronicleQueue,
    time: &SetTimeProvider,
    days: &[i64],
    per_day: u64,
) -> Vec<(u64, String)> {
    let mut appender = q.create_appender().unwrap();
    let mut out = Vec::new();
    for &day in days {
        time.set(day * DAY);
        for i in 0..per_day {
            let text = format!("d{day}-{i}");
            out.push((appender.write_text(&text).unwrap(), text));
        }
    }
    out
}

#[test]
fn move_to_index_lands_on_every_excerpt_across_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(0));
    let rc = RollCycle::TEST4_DAILY; // index spacing 4
    let q = queue(dir.path(), rc, &time);
    let written = fill(&q, &time, &[3, 4, 7], 37);
    let mut tailer = q.create_tailer().unwrap();
    for (index, text) in written.iter().rev() {
        assert!(tailer.move_to_index(*index).unwrap(), "{index:#x}");
        assert_eq!(tailer.index(), *index);
        assert_eq!(tailer.read_text().unwrap().as_ref(), Some(text));
    }
    // Reading on from a seek continues in order, across the roll.
    let (index, _) = written[36];
    assert!(tailer.move_to_index(index).unwrap());
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d3-36"));
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d4-0"));
}

#[test]
fn move_to_index_is_false_where_there_is_no_excerpt() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(0));
    let rc = RollCycle::TEST4_DAILY;
    let q = queue(dir.path(), rc, &time);
    fill(&q, &time, &[3, 5], 10);
    let mut tailer = q.create_tailer().unwrap();
    assert!(
        !tailer.move_to_index(rc.to_index(3, 10)).unwrap(),
        "past the end of a cycle"
    );
    assert!(
        !tailer.move_to_index(rc.to_index(5, 10)).unwrap(),
        "past the end"
    );
    assert!(
        !tailer.move_to_index(rc.to_index(4, 0)).unwrap(),
        "a cycle with no file"
    );
    assert!(
        !tailer.move_to_index(rc.to_index(2, 0)).unwrap(),
        "before the start"
    );
    assert!(tailer.move_to_index(rc.to_index(5, 9)).unwrap());
}

#[test]
fn to_start_and_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(0));
    let q = queue(dir.path(), RollCycle::TEST_DAILY, &time);
    let written = fill(&q, &time, &[2, 3], 5);
    let mut tailer = q.create_tailer().unwrap();
    tailer.to_end().unwrap();
    assert_eq!(tailer.read_text().unwrap(), None);
    let mut appender = q.create_appender().unwrap();
    let later = appender.write_text("later").unwrap();
    assert_eq!(later, written.last().unwrap().0 + 1);
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("later"));
    assert_eq!(tailer.read_text().unwrap(), None);

    tailer.to_start().unwrap();
    assert_eq!(tailer.index(), written[0].0);
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-0"));
    assert!(tailer.move_to_cycle(3).unwrap());
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d3-0"));
    assert!(!tailer.move_to_cycle(9).unwrap());
}

#[test]
fn excerpts_in_cycle_and_the_index_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(0));
    let rc = RollCycle::TEST2_DAILY;
    let written = {
        let q = queue(dir.path(), rc, &time);
        fill(&q, &time, &[1, 2], 9)
    };
    let q = queue(dir.path(), rc, &time);
    assert_eq!(q.excerpts_in_cycle(1).unwrap(), 9);
    assert_eq!(q.excerpts_in_cycle(2).unwrap(), 9);
    assert_eq!(q.excerpts_in_cycle(5).unwrap(), 0);
    assert_eq!(q.last_index().unwrap(), Some(written.last().unwrap().0));
    let mut tailer = q.create_tailer().unwrap();
    assert!(tailer.move_to_index(written[13].0).unwrap());
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("d2-4"));
    // A reopened appender continues the sequence.
    time.set(2 * DAY);
    let next = q.create_appender().unwrap().write_text("again").unwrap();
    assert_eq!(next, rc.to_index(2, 9));
}

#[test]
fn edge_counts_around_the_index_spacing() {
    for (rc, n) in [
        (RollCycle::TEST_DAILY, 1u64), // spacing 1, one excerpt
        (RollCycle::TEST8_DAILY, 8),   // exactly the spacing
        (RollCycle::TEST8_DAILY, 9),
        (RollCycle::TEST4_DAILY, 32 * 4 + 1), // past one secondary array
    ] {
        let dir = tempfile::tempdir().unwrap();
        let time = Arc::new(SetTimeProvider::new(0));
        let q = queue(dir.path(), rc, &time);
        let written = fill(&q, &time, &[1], n);
        assert_eq!(q.excerpts_in_cycle(1).unwrap(), n, "{}", rc.name());
        let mut tailer = q.create_tailer().unwrap();
        for (index, text) in &written {
            assert!(
                tailer.move_to_index(*index).unwrap(),
                "{} {index}",
                rc.name()
            );
            assert_eq!(tailer.read_text().unwrap().as_ref(), Some(text));
        }
    }
}

#[test]
fn a_full_cycle_refuses_more_excerpts() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(DAY));
    let rc = RollCycle::TEST_DAILY; // 8 x 8 x 1 = 64 excerpts per cycle
    let q = queue(dir.path(), rc, &time);
    assert_eq!(rc.max_messages_per_cycle(), 64);
    let mut appender = q.create_appender().unwrap();
    for i in 0..64 {
        appender.write_text(&format!("m{i}")).unwrap();
    }
    assert!(matches!(
        appender.write_text("one too many"),
        Err(Error::CycleFull { cycle: 1, max: 64 })
    ));
    assert_eq!(q.excerpts_in_cycle(1).unwrap(), 64);
    let mut tailer = q.create_tailer().unwrap();
    assert!(tailer.move_to_index(rc.to_index(1, 63)).unwrap());
    assert_eq!(tailer.read_text().unwrap().as_deref(), Some("m63"));
}

#[test]
fn index_blocks_are_metadata_and_never_counted_or_read() {
    let dir = tempfile::tempdir().unwrap();
    let time = Arc::new(SetTimeProvider::new(0));
    let q = queue(dir.path(), RollCycle::TEST_DAILY, &time);
    let written = fill(&q, &time, &[1], 20);
    let mut tailer = q.create_tailer().unwrap();
    let mut read = Vec::new();
    while let Some(t) = tailer.read_text().unwrap() {
        read.push(t);
    }
    assert_eq!(
        read,
        written.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>()
    );
}
