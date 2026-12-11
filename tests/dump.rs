//! cq-core-t08: dump and the cq-dump binary (D-1).

use std::process::Command;
use std::sync::Arc;

use chronicle_queue::{ChronicleQueue, RollCycle, SetTimeProvider};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn filled(dir: &std::path::Path) -> (ChronicleQueue, Vec<u64>) {
    let time = Arc::new(SetTimeProvider::new(2 * DAY));
    let q = ChronicleQueue::builder(dir)
        .roll_cycle(RollCycle::TEST_DAILY)
        .time_provider(time.clone())
        .build()
        .unwrap();
    let mut a = q.create_appender().unwrap();
    let mut idx = vec![a.write_text("hello world").unwrap()];
    idx.push(a.write_bytes(&[0x00, 0xff, 0x10]).unwrap());
    time.set(3 * DAY);
    idx.push(a.write_text("next day").unwrap());
    (q, idx)
}

#[test]
fn dump_lists_every_excerpt_with_text_or_hex() {
    let dir = tempfile::tempdir().unwrap();
    let (q, idx) = filled(dir.path());
    let out = q.dump(false).unwrap();
    let lines: Vec<&str> = out.lines().filter(|l| l.starts_with("index=")).collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(
        lines[0].contains(&format!("index={:#x}", idx[0])),
        "{}",
        lines[0]
    );
    assert!(lines[0].contains("cycle=2") && lines[0].contains("len=11"));
    assert!(lines[0].ends_with("text: hello world"));
    assert!(lines[1].ends_with("hex: 00 ff 10"), "{}", lines[1]);
    assert!(lines[2].contains("cycle=3") && lines[2].ends_with("text: next day"));
    assert!(!out.contains("metadata"), "metadata only when asked");

    let with_meta = q.dump(true).unwrap();
    assert!(
        with_meta.lines().any(|l| l.starts_with("metadata ")),
        "{with_meta}"
    );
    assert!(
        with_meta.lines().any(|l| l.contains("end of file")),
        "{with_meta}"
    );
}

#[test]
fn the_cq_dump_binary_prints_the_same_and_fails_on_a_missing_directory() {
    let dir = tempfile::tempdir().unwrap();
    let (q, _) = filled(dir.path());
    let bin = env!("CARGO_BIN_EXE_cq-dump");
    let out = Command::new(bin).arg(dir.path()).output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        q.dump(false).unwrap()
    );
    let meta = Command::new(bin)
        .arg(dir.path())
        .arg("--metadata")
        .output()
        .unwrap();
    assert!(
        String::from_utf8(meta.stdout)
            .unwrap()
            .contains("metadata ")
    );

    let missing = Command::new(bin)
        .arg(dir.path().join("nope"))
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(!missing.stderr.is_empty());
    let usage = Command::new(bin).output().unwrap();
    assert!(!usage.status.success());
}

#[test]
fn an_empty_queue_dumps_its_header_only() {
    let dir = tempfile::tempdir().unwrap();
    let q = ChronicleQueue::builder(dir.path()).build().unwrap();
    let out = q.dump(false).unwrap();
    assert!(out.lines().all(|l| !l.starts_with("index=")));
    assert!(out.contains("FAST_DAILY"), "{out}");
}
