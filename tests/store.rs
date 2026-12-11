//! cq-core-t02: the cycle store file (spec §3).
#![allow(clippy::manual_is_multiple_of)] // a locked test line predates this lint fix (F-001)

use chronicle_queue::Error;
use chronicle_queue::store::{
    DATA_START, END_OF_FILE, Header, LENGTH_MASK, META_DATA, NOT_COMPLETE, Record, StoreFile,
};

const BLOCK: u64 = 64 * 1024;

fn records(store: &mut StoreFile) -> Vec<(bool, Vec<u8>)> {
    let mut out = Vec::new();
    let mut pos = DATA_START;
    loop {
        match store.read_at(pos).unwrap() {
            Record::Excerpt {
                len,
                metadata,
                next,
            } => {
                out.push((metadata, store.payload(pos, len).to_vec()));
                pos = next;
            }
            Record::Empty | Record::NotComplete { .. } | Record::EndOfFile => return out,
        }
    }
}

#[test]
fn excerpts_round_trip_through_a_reopened_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("19700101F.cqr");
    let mut store = StoreFile::create(&path, 7, BLOCK).unwrap();
    assert_eq!(store.cycle(), 7);
    let mut pos = DATA_START;
    for payload in [&b"hello"[..], b"world!!!", b"x"] {
        pos = store.append(pos, payload, false).unwrap();
    }
    pos = store.append(pos, b"index-block", true).unwrap();
    assert_eq!(store.end_of_data().unwrap(), pos);
    drop(store);

    let mut store = StoreFile::open(&path, BLOCK, false).unwrap();
    assert_eq!(store.cycle(), 7);
    assert_eq!(
        records(&mut store),
        vec![
            (false, b"hello".to_vec()),
            (false, b"world!!!".to_vec()),
            (false, b"x".to_vec()),
            (true, b"index-block".to_vec()),
        ]
    );
    assert_eq!(store.end_of_data().unwrap(), pos);
}

#[test]
fn header_words_follow_s2() {
    assert_eq!(NOT_COMPLETE, 0x8000_0000);
    assert_eq!(META_DATA, 0x4000_0000);
    assert_eq!(LENGTH_MASK, 0x3FFF_FFFF);
    let h = Header::encode(5, true, false).unwrap();
    assert_eq!(h, META_DATA | 5);
    assert_eq!(Header::encode(5, false, true).unwrap(), NOT_COMPLETE | 5);
    assert!(Header::encode(LENGTH_MASK as usize, false, false).is_ok());
    assert!(matches!(
        Header::encode(LENGTH_MASK as usize + 1, false, false),
        Err(Error::InvalidArgument(_))
    ));
    assert_ne!(END_OF_FILE, 0);

    // Excerpts start on 4-byte boundaries: a 5-byte payload takes 4 + 8 bytes.
    let dir = tempfile::tempdir().unwrap();
    let mut store = StoreFile::create(dir.path().join("a.cqr"), 0, BLOCK).unwrap();
    let next = store.append(DATA_START, b"12345", false).unwrap();
    assert_eq!(next, DATA_START + 12);
    assert_eq!(next % 4, 0);
    assert_eq!(store.header_at(DATA_START), 5);
}

#[test]
fn a_reader_never_sees_an_unpublished_excerpt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.cqr");
    let mut writer = StoreFile::create(&path, 0, BLOCK).unwrap();
    let mut reader = StoreFile::open(&path, BLOCK, false).unwrap();
    assert!(matches!(reader.read_at(DATA_START).unwrap(), Record::Empty));

    writer.claim(DATA_START, 3, false).unwrap();
    assert!(matches!(
        reader.read_at(DATA_START).unwrap(),
        Record::NotComplete { len: 3 }
    ));
    writer.write_payload(DATA_START, b"abc").unwrap();
    assert!(matches!(
        reader.read_at(DATA_START).unwrap(),
        Record::NotComplete { .. }
    ));
    writer.publish(DATA_START).unwrap();
    match reader.read_at(DATA_START).unwrap() {
        Record::Excerpt { len, metadata, .. } => {
            assert_eq!((len, metadata), (3, false));
            assert_eq!(reader.payload(DATA_START, len), b"abc");
        }
        other => panic!("expected the excerpt, got {other:?}"),
    }
}

#[test]
fn end_of_file_stops_reading_and_writing() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = StoreFile::create(dir.path().join("a.cqr"), 0, BLOCK).unwrap();
    let pos = store.append(DATA_START, b"last", false).unwrap();
    store.write_end_of_file(pos).unwrap();
    assert!(matches!(store.read_at(pos).unwrap(), Record::EndOfFile));
    assert!(store.is_end_of_file_written().unwrap());
    assert!(store.append(pos, b"more", false).is_err());
    assert_eq!(records(&mut store), vec![(false, b"last".to_vec())]);
}

#[test]
fn files_grow_by_block_size_and_fit_large_excerpts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.cqr");
    let mut store = StoreFile::create(&path, 0, BLOCK).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), BLOCK);
    let payload = vec![7u8; 1000];
    let mut pos = DATA_START;
    for _ in 0..100 {
        pos = store.append(pos, &payload, false).unwrap();
    }
    let len = std::fs::metadata(&path).unwrap().len();
    assert!(len > BLOCK && len % BLOCK == 0, "grew in blocks: {len}");

    let big = vec![9u8; 3 * BLOCK as usize + 17];
    let end = store.append(pos, &big, false).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() >= end);
    drop(store);

    let mut store = StoreFile::open(&path, BLOCK, false).unwrap();
    let all = records(&mut store);
    assert_eq!(all.len(), 101);
    assert_eq!(all[100].1, big);
}

#[test]
fn a_reader_follows_a_file_another_handle_grew() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.cqr");
    let mut writer = StoreFile::create(&path, 0, BLOCK).unwrap();
    let mut reader = StoreFile::open(&path, BLOCK, false).unwrap();
    let big = vec![1u8; 2 * BLOCK as usize];
    let pos = writer.append(DATA_START, &big, false).unwrap();
    writer.append(pos, b"after", false).unwrap();
    let all = records(&mut reader);
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].1, b"after");
}

#[test]
fn bad_files_are_rejected_and_a_bare_header_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let junk = dir.path().join("junk.cqr");
    std::fs::write(&junk, b"not a queue file at all, definitely not").unwrap();
    assert!(matches!(
        StoreFile::open(&junk, BLOCK, false),
        Err(Error::Corrupt(_))
    ));
    assert!(matches!(
        StoreFile::open(dir.path().join("missing.cqr"), BLOCK, false),
        Err(Error::Io(_))
    ));

    let path = dir.path().join("a.cqr");
    drop(StoreFile::create(&path, 3, BLOCK).unwrap());
    let f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    f.set_len(DATA_START).unwrap();
    let mut store = StoreFile::open(&path, BLOCK, true).unwrap();
    assert!(matches!(store.read_at(DATA_START).unwrap(), Record::Empty));
    let next = store.append(DATA_START, b"grows again", false).unwrap();
    assert_eq!(store.end_of_data().unwrap(), next);
}

#[test]
fn an_empty_excerpt_is_never_stored_but_empty_metadata_is() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = StoreFile::create(dir.path().join("a.cqr"), 0, BLOCK).unwrap();
    assert!(matches!(
        store.append(DATA_START, b"", false),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(store.read_at(DATA_START).unwrap(), Record::Empty));
    let next = store.append(DATA_START, b"", true).unwrap();
    assert_eq!(next, DATA_START + 4);
    assert_eq!(records(&mut store), vec![(true, Vec::new())]);
}

#[test]
fn a_read_only_handle_cannot_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.cqr");
    drop(StoreFile::create(&path, 0, BLOCK).unwrap());
    let mut store = StoreFile::open(&path, BLOCK, false).unwrap();
    assert!(store.append(DATA_START, b"no", false).is_err());
}
