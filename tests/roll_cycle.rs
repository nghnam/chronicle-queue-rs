//! cq-core-t01: roll cycles, index arithmetic, file names, time providers (spec §1).

use chronicle_queue::{RollCycle, SetTimeProvider, SystemTimeProvider, TimeProvider};

const MIN: u32 = 60 * 1000;
const HOUR: u32 = 60 * MIN;
const DAY: u32 = 24 * HOUR;

/// RC-2: the Java table, verbatim: (name, length, index count, index spacing, pattern).
const TABLE: &[(&str, u32, u32, u32, &str)] = &[
    ("FIVE_MINUTELY", 5 * MIN, 2048, 256, "yyyyMMdd-HHmm'V'"),
    ("TEN_MINUTELY", 10 * MIN, 2048, 256, "yyyyMMdd-HHmm'X'"),
    ("TWENTY_MINUTELY", 20 * MIN, 2048, 256, "yyyyMMdd-HHmm'XX'"),
    ("HALF_HOURLY", 30 * MIN, 2048, 256, "yyyyMMdd-HHmm'H'"),
    ("FAST_HOURLY", HOUR, 4096, 256, "yyyyMMdd-HH'F'"),
    ("TWO_HOURLY", 2 * HOUR, 4096, 256, "yyyyMMdd-HH'II'"),
    ("FOUR_HOURLY", 4 * HOUR, 4096, 256, "yyyyMMdd-HH'IV'"),
    ("SIX_HOURLY", 6 * HOUR, 4096, 256, "yyyyMMdd-HH'VI'"),
    ("FAST_DAILY", DAY, 4096, 256, "yyyyMMdd'F'"),
    ("WEEKLY", 7 * DAY, 4096, 256, "yyyyMMdd'W'"),
    ("MINUTELY", MIN, 2048, 16, "yyyyMMdd-HHmm"),
    ("HOURLY", HOUR, 4096, 16, "yyyyMMdd-HH"),
    ("DAILY", DAY, 8192, 64, "yyyyMMdd"),
    ("LARGE_HOURLY", HOUR, 8192, 64, "yyyyMMdd-HH'L'"),
    ("LARGE_DAILY", DAY, 32768, 128, "yyyyMMdd'L'"),
    ("XLARGE_DAILY", DAY, 32768, 256, "yyyyMMdd'X'"),
    ("HUGE_DAILY", DAY, 32768, 1024, "yyyyMMdd'H'"),
    ("SMALL_DAILY", DAY, 8192, 8, "yyyyMMdd'S'"),
    ("LARGE_HOURLY_SPARSE", HOUR, 4096, 1024, "yyyyMMdd-HH'LS'"),
    (
        "LARGE_HOURLY_XSPARSE",
        HOUR,
        2048,
        1 << 20,
        "yyyyMMdd-HH'LX'",
    ),
    ("HUGE_DAILY_XSPARSE", DAY, 16384, 1 << 20, "yyyyMMdd'HX'"),
    ("TEST_SECONDLY", 1000, 2048, 4, "yyyyMMdd-HHmmss'T'"),
    ("TEST4_SECONDLY", 1000, 32, 4, "yyyyMMdd-HHmmss'T4'"),
    ("TEST_HOURLY", HOUR, 16, 4, "yyyyMMdd-HH'T'"),
    ("TEST_DAILY", DAY, 8, 1, "yyyyMMdd'T1'"),
    ("TEST2_DAILY", DAY, 16, 2, "yyyyMMdd'T2'"),
    ("TEST4_DAILY", DAY, 32, 4, "yyyyMMdd'T4'"),
    ("TEST8_DAILY", DAY, 128, 8, "yyyyMMdd'T8'"),
];

fn log2(x: u64) -> u32 {
    63 - x.leading_zeros()
}

#[test]
fn every_java_roll_cycle_exists_with_its_parameters() {
    assert_eq!(RollCycle::all().len(), TABLE.len());
    for &(name, length, count, spacing, pattern) in TABLE {
        let rc = RollCycle::by_name(name).unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(rc.name(), name);
        assert_eq!(rc.length_millis(), length, "{name}");
        assert_eq!(rc.index_count(), count, "{name}");
        assert_eq!(rc.index_spacing(), spacing, "{name}");
        assert_eq!(rc.format(), pattern, "{name}");
        let epoch = if name == "WEEKLY" { 259_200_000 } else { 0 };
        assert_eq!(rc.default_epoch(), epoch, "{name}");
    }
    assert!(RollCycle::by_name("NOPE").is_none());
    assert_eq!(RollCycle::default().name(), "FAST_DAILY");
}

#[test]
fn index_arithmetic_follows_rc3_for_every_cycle() {
    for rc in RollCycle::all() {
        let (count, spacing) = (rc.index_count() as u64, rc.index_spacing() as u64);
        let shift = 32.max(log2(count) * 2 + log2(spacing));
        assert_eq!(rc.cycle_shift(), shift, "{}", rc.name());
        let mask = (1u64 << shift) - 1;
        assert_eq!(
            rc.max_messages_per_cycle(),
            mask.min(count * count * spacing),
            "{}",
            rc.name()
        );
        for &(cycle, seq) in &[
            (0u32, 0u64),
            (1, 1),
            (20_000, 12_345),
            (0x7fff_ffff >> (shift - 32).min(31), 7),
        ] {
            let index = rc.to_index(cycle, seq);
            assert_eq!(index, ((cycle as u64) << shift) + (seq & mask));
            assert_eq!(rc.to_cycle(index), cycle, "{}", rc.name());
            assert_eq!(rc.to_sequence(index), seq, "{}", rc.name());
        }
        let last = rc.max_messages_per_cycle() - 1;
        assert_eq!(rc.to_sequence(rc.to_index(3, last)), last);
        assert_eq!(rc.to_cycle(rc.to_index(3, last)), 3);
    }
}

#[test]
fn non_power_of_two_index_parameters_round_up() {
    let rc = RollCycle::custom("ODD", "yyyyMMdd'O'", DAY, 100, 3);
    assert_eq!((rc.index_count(), rc.index_spacing()), (128, 4));
    let tiny = RollCycle::custom("TINY", "yyyyMMdd'Y'", DAY, 2, 0);
    assert_eq!((tiny.index_count(), tiny.index_spacing()), (8, 1));
}

#[test]
fn current_cycle_follows_rc1() {
    let daily = RollCycle::by_name("FAST_DAILY").unwrap();
    let time = SetTimeProvider::new(0);
    assert_eq!(daily.current(&time, 0), 0);
    time.set(DAY as i64 - 1);
    assert_eq!(daily.current(&time, 0), 0, "last millisecond of cycle 0");
    time.set(DAY as i64);
    assert_eq!(daily.current(&time, 0), 1);
    time.advance(10 * DAY as i64 + 5);
    assert_eq!(daily.current(&time, 0), 11);
    // 2026-12-11T22:00:00Z: day 20_798 after the epoch.
    time.set(1_797_026_400_000);
    assert_eq!(daily.current(&time, 0), 20_798);
    assert_eq!(
        daily.current(&time, HOUR as i64 * 23),
        20_797,
        "an epoch shifts the boundary"
    );

    let weekly = RollCycle::by_name("WEEKLY").unwrap();
    time.set(259_200_000); // Sunday 1970-01-04
    assert_eq!(weekly.current(&time, weekly.default_epoch()), 0);
    time.set(259_200_000 + 7 * DAY as i64);
    assert_eq!(weekly.current(&time, weekly.default_epoch()), 1);

    let now = SystemTimeProvider.current_time_millis();
    assert!(now > 1_700_000_000_000);
}

#[test]
fn file_names_follow_rc4_and_parse_back() {
    let daily = RollCycle::by_name("DAILY").unwrap();
    assert_eq!(daily.file_name(20_798, 0), "20261211.cqr");
    assert_eq!(daily.file_name(0, 0), "19700101.cqr");
    let hourly = RollCycle::by_name("FAST_HOURLY").unwrap();
    assert_eq!(hourly.file_name(20_798 * 24 + 10, 0), "20261211-10F.cqr");
    let secondly = RollCycle::by_name("TEST_SECONDLY").unwrap();
    assert_eq!(secondly.file_name(61, 0), "19700101-000101T.cqr");
    let five = RollCycle::by_name("FIVE_MINUTELY").unwrap();
    assert_eq!(five.file_name(3, 0), "19700101-0015V.cqr");
    let weekly = RollCycle::by_name("WEEKLY").unwrap();
    assert_eq!(weekly.file_name(0, weekly.default_epoch()), "19700104W.cqr");
    assert_eq!(daily.file_name(30_000, 0), "20520220.cqr", "past 2038");

    for rc in RollCycle::all() {
        let epoch = rc.default_epoch();
        for cycle in [0u32, 1, 17, 20_798, 400_000] {
            let cycle = cycle.min(u32::MAX / 2);
            let name = rc.file_name(cycle, epoch);
            assert!(name.ends_with(".cqr"));
            assert_eq!(
                rc.parse_file_name(&name, epoch),
                Some(cycle),
                "{} {name}",
                rc.name()
            );
        }
        assert_eq!(rc.parse_file_name("garbage.cqr", epoch), None);
        assert_eq!(rc.parse_file_name("metadata.cqm", epoch), None);
    }
    assert_eq!(
        daily.parse_file_name("20261211F.cqr", 0),
        None,
        "another cycle's suffix"
    );
}
