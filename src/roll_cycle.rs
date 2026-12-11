//! Roll cycles (spec §1): how time maps to cycles, how indexes encode a cycle and a sequence
//! number (RC-3, Java `RollCycleArithmetic`), and how a cycle names its file (RC-4).

use crate::time::TimeProvider;

const MIN: u32 = 60 * 1000;
const HOUR: u32 = 60 * MIN;
const DAY: u32 = 24 * HOUR;
/// WEEKLY's epoch: 1970-01-04T00:00Z, a Sunday (Java `RollCycleArithmetic.SUNDAY_00_00`).
pub const SUNDAY_00_00: i64 = 259_200_000;
/// The largest index count a cycle may use (Java `RollCycle.MAX_INDEX_COUNT`).
pub const MAX_INDEX_COUNT: u32 = 32 << 10;
/// The extension of a cycle file.
pub const FILE_SUFFIX: &str = ".cqr";

/// A roll cycle: its name, file-name pattern, length, default epoch and index layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RollCycle {
    name: &'static str,
    format: &'static str,
    length_millis: u32,
    default_epoch: i64,
    index_count: u32,
    index_spacing: u32,
    cycle_shift: u32,
}

const fn next_pow2(n: u32, min: u32) -> u32 {
    let n = if n < min { min } else { n };
    n.next_power_of_two()
}

const fn log2(n: u32) -> u32 {
    31 - n.leading_zeros()
}

impl RollCycle {
    const fn new(
        name: &'static str,
        format: &'static str,
        length_millis: u32,
        index_count: u32,
        index_spacing: u32,
        default_epoch: i64,
    ) -> RollCycle {
        let index_count = next_pow2(index_count, 8);
        let index_spacing = next_pow2(index_spacing, 1);
        let bits = log2(index_count) * 2 + log2(index_spacing);
        RollCycle {
            name,
            format,
            length_millis,
            default_epoch,
            index_count,
            index_spacing,
            cycle_shift: if bits > 32 { bits } else { 32 },
        }
    }

    /// A roll cycle outside the named set. Index count and spacing round up to powers of two
    /// (count at least 8, spacing at least 1), as Java does.
    pub const fn custom(
        name: &'static str,
        format: &'static str,
        length_millis: u32,
        index_count: u32,
        index_spacing: u32,
    ) -> RollCycle {
        RollCycle::new(name, format, length_millis, index_count, index_spacing, 0)
    }

    pub const FIVE_MINUTELY: RollCycle = RollCycle::new(
        "FIVE_MINUTELY",
        "yyyyMMdd-HHmm'V'",
        5 * MIN,
        2 << 10,
        256,
        0,
    );
    pub const TEN_MINUTELY: RollCycle = RollCycle::new(
        "TEN_MINUTELY",
        "yyyyMMdd-HHmm'X'",
        10 * MIN,
        2 << 10,
        256,
        0,
    );
    pub const TWENTY_MINUTELY: RollCycle = RollCycle::new(
        "TWENTY_MINUTELY",
        "yyyyMMdd-HHmm'XX'",
        20 * MIN,
        2 << 10,
        256,
        0,
    );
    pub const HALF_HOURLY: RollCycle =
        RollCycle::new("HALF_HOURLY", "yyyyMMdd-HHmm'H'", 30 * MIN, 2 << 10, 256, 0);
    pub const FAST_HOURLY: RollCycle =
        RollCycle::new("FAST_HOURLY", "yyyyMMdd-HH'F'", HOUR, 4 << 10, 256, 0);
    pub const TWO_HOURLY: RollCycle =
        RollCycle::new("TWO_HOURLY", "yyyyMMdd-HH'II'", 2 * HOUR, 4 << 10, 256, 0);
    pub const FOUR_HOURLY: RollCycle =
        RollCycle::new("FOUR_HOURLY", "yyyyMMdd-HH'IV'", 4 * HOUR, 4 << 10, 256, 0);
    pub const SIX_HOURLY: RollCycle =
        RollCycle::new("SIX_HOURLY", "yyyyMMdd-HH'VI'", 6 * HOUR, 4 << 10, 256, 0);
    pub const FAST_DAILY: RollCycle =
        RollCycle::new("FAST_DAILY", "yyyyMMdd'F'", DAY, 4 << 10, 256, 0);
    pub const WEEKLY: RollCycle =
        RollCycle::new("WEEKLY", "yyyyMMdd'W'", 7 * DAY, 4 << 10, 256, SUNDAY_00_00);
    pub const MINUTELY: RollCycle =
        RollCycle::new("MINUTELY", "yyyyMMdd-HHmm", MIN, 2 << 10, 16, 0);
    pub const HOURLY: RollCycle = RollCycle::new("HOURLY", "yyyyMMdd-HH", HOUR, 4 << 10, 16, 0);
    pub const DAILY: RollCycle = RollCycle::new("DAILY", "yyyyMMdd", DAY, 8 << 10, 64, 0);
    pub const LARGE_HOURLY: RollCycle =
        RollCycle::new("LARGE_HOURLY", "yyyyMMdd-HH'L'", HOUR, 8 << 10, 64, 0);
    pub const LARGE_DAILY: RollCycle =
        RollCycle::new("LARGE_DAILY", "yyyyMMdd'L'", DAY, MAX_INDEX_COUNT, 128, 0);
    pub const XLARGE_DAILY: RollCycle =
        RollCycle::new("XLARGE_DAILY", "yyyyMMdd'X'", DAY, MAX_INDEX_COUNT, 256, 0);
    pub const HUGE_DAILY: RollCycle =
        RollCycle::new("HUGE_DAILY", "yyyyMMdd'H'", DAY, MAX_INDEX_COUNT, 1024, 0);
    pub const SMALL_DAILY: RollCycle =
        RollCycle::new("SMALL_DAILY", "yyyyMMdd'S'", DAY, 8 << 10, 8, 0);
    pub const LARGE_HOURLY_SPARSE: RollCycle = RollCycle::new(
        "LARGE_HOURLY_SPARSE",
        "yyyyMMdd-HH'LS'",
        HOUR,
        4 << 10,
        1024,
        0,
    );
    pub const LARGE_HOURLY_XSPARSE: RollCycle = RollCycle::new(
        "LARGE_HOURLY_XSPARSE",
        "yyyyMMdd-HH'LX'",
        HOUR,
        2 << 10,
        1 << 20,
        0,
    );
    pub const HUGE_DAILY_XSPARSE: RollCycle = RollCycle::new(
        "HUGE_DAILY_XSPARSE",
        "yyyyMMdd'HX'",
        DAY,
        16 << 10,
        1 << 20,
        0,
    );
    pub const TEST_SECONDLY: RollCycle =
        RollCycle::new("TEST_SECONDLY", "yyyyMMdd-HHmmss'T'", 1000, 2_048, 4, 0);
    pub const TEST4_SECONDLY: RollCycle =
        RollCycle::new("TEST4_SECONDLY", "yyyyMMdd-HHmmss'T4'", 1000, 32, 4, 0);
    pub const TEST_HOURLY: RollCycle =
        RollCycle::new("TEST_HOURLY", "yyyyMMdd-HH'T'", HOUR, 16, 4, 0);
    pub const TEST_DAILY: RollCycle = RollCycle::new("TEST_DAILY", "yyyyMMdd'T1'", DAY, 8, 1, 0);
    pub const TEST2_DAILY: RollCycle = RollCycle::new("TEST2_DAILY", "yyyyMMdd'T2'", DAY, 16, 2, 0);
    pub const TEST4_DAILY: RollCycle = RollCycle::new("TEST4_DAILY", "yyyyMMdd'T4'", DAY, 32, 4, 0);
    pub const TEST8_DAILY: RollCycle =
        RollCycle::new("TEST8_DAILY", "yyyyMMdd'T8'", DAY, 128, 8, 0);

    /// Every named roll cycle of spec RC-2.
    pub fn all() -> &'static [RollCycle] {
        &ALL
    }

    /// A named roll cycle.
    pub fn by_name(name: &str) -> Option<RollCycle> {
        ALL.iter().copied().find(|rc| rc.name == name)
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The file-name pattern (RC-4).
    pub fn format(&self) -> &'static str {
        self.format
    }

    pub fn length_millis(&self) -> u32 {
        self.length_millis
    }

    pub fn default_epoch(&self) -> i64 {
        self.default_epoch
    }

    pub fn index_count(&self) -> u32 {
        self.index_count
    }

    pub fn index_spacing(&self) -> u32 {
        self.index_spacing
    }

    pub fn cycle_shift(&self) -> u32 {
        self.cycle_shift
    }

    pub fn sequence_mask(&self) -> u64 {
        (1u64 << self.cycle_shift) - 1
    }

    /// The most excerpts one cycle may hold (RC-3).
    pub fn max_messages_per_cycle(&self) -> u64 {
        let capacity =
            self.index_count as u64 * self.index_count as u64 * self.index_spacing as u64;
        self.sequence_mask().min(capacity)
    }

    /// The index of sequence number `sequence` in `cycle`.
    pub fn to_index(&self, cycle: u32, sequence: u64) -> u64 {
        ((cycle as u64) << self.cycle_shift) + (sequence & self.sequence_mask())
    }

    pub fn to_sequence(&self, index: u64) -> u64 {
        index & self.sequence_mask()
    }

    pub fn to_cycle(&self, index: u64) -> u32 {
        ((index >> self.cycle_shift) & 0x7fff_ffff) as u32
    }

    /// The current cycle (RC-1); times before the epoch are cycle 0.
    pub fn current(&self, time: &dyn TimeProvider, epoch: i64) -> u32 {
        let since = time.current_time_millis() - epoch;
        if since <= 0 {
            return 0;
        }
        (since / self.length_millis as i64).min(u32::MAX as i64) as u32
    }

    /// When `cycle` starts, in milliseconds since the Unix epoch.
    pub fn cycle_start_millis(&self, cycle: u32, epoch: i64) -> i64 {
        epoch + cycle as i64 * self.length_millis as i64
    }

    /// The file `cycle` lives in (RC-4).
    pub fn file_name(&self, cycle: u32, epoch: i64) -> String {
        let t = self.cycle_start_millis(cycle, epoch);
        let mut out = format_time(self.format, t);
        out.push_str(FILE_SUFFIX);
        out
    }

    /// The cycle a file name belongs to, or `None` when the name is not one of this cycle's files.
    pub fn parse_file_name(&self, name: &str, epoch: i64) -> Option<u32> {
        let stem = name.strip_suffix(FILE_SUFFIX)?;
        let millis = parse_time(self.format, stem)?;
        // A name drops what its pattern cannot show (an epoch of 1 s under an hourly pattern), so
        // it reads up to one pattern unit early: round up, then check the name formats back.
        let since = millis - epoch;
        let len = self.length_millis as i64;
        let cycle =
            u32::try_from(since.div_euclid(len) + i64::from(since.rem_euclid(len) != 0)).ok()?;
        (self.file_name(cycle, epoch) == name).then_some(cycle)
    }
}

impl Default for RollCycle {
    /// FAST_DAILY, the default of a new queue (RC-2).
    fn default() -> Self {
        RollCycle::FAST_DAILY
    }
}

static ALL: [RollCycle; 28] = [
    RollCycle::FIVE_MINUTELY,
    RollCycle::TEN_MINUTELY,
    RollCycle::TWENTY_MINUTELY,
    RollCycle::HALF_HOURLY,
    RollCycle::FAST_HOURLY,
    RollCycle::TWO_HOURLY,
    RollCycle::FOUR_HOURLY,
    RollCycle::SIX_HOURLY,
    RollCycle::FAST_DAILY,
    RollCycle::WEEKLY,
    RollCycle::MINUTELY,
    RollCycle::HOURLY,
    RollCycle::DAILY,
    RollCycle::LARGE_HOURLY,
    RollCycle::LARGE_DAILY,
    RollCycle::XLARGE_DAILY,
    RollCycle::HUGE_DAILY,
    RollCycle::SMALL_DAILY,
    RollCycle::LARGE_HOURLY_SPARSE,
    RollCycle::LARGE_HOURLY_XSPARSE,
    RollCycle::HUGE_DAILY_XSPARSE,
    RollCycle::TEST_SECONDLY,
    RollCycle::TEST4_SECONDLY,
    RollCycle::TEST_HOURLY,
    RollCycle::TEST_DAILY,
    RollCycle::TEST2_DAILY,
    RollCycle::TEST4_DAILY,
    RollCycle::TEST8_DAILY,
];

// ------------------------------------------------------------------ pattern formatting (UTC)

/// One piece of a file-name pattern.
enum Token<'a> {
    Field(char, usize),
    Literal(&'a str),
}

fn tokens(pattern: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        if c == '\'' {
            let body = &rest[1..];
            let end = body.find('\'').unwrap_or(body.len());
            out.push(Token::Literal(&body[..end]));
            rest = body.get(end + 1..).unwrap_or("");
        } else if c.is_ascii_alphabetic() {
            let n = rest.chars().take_while(|&x| x == c).count();
            out.push(Token::Field(c, n));
            rest = &rest[n..];
        } else {
            out.push(Token::Literal(&rest[..c.len_utf8()]));
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian (H. Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn format_time(pattern: &str, millis: i64) -> String {
    let days = millis.div_euclid(DAY as i64);
    let secs = millis.rem_euclid(DAY as i64) / 1000;
    let (y, mo, d) = civil_from_days(days);
    let mut out = String::new();
    for t in tokens(pattern) {
        match t {
            Token::Literal(s) => out.push_str(s),
            Token::Field(c, n) => {
                let v = match c {
                    'y' | 'Y' => y,
                    'M' => mo as i64,
                    'd' => d as i64,
                    'H' => secs / 3600,
                    'm' => secs / 60 % 60,
                    's' => secs % 60,
                    _ => 0,
                };
                out.push_str(&format!("{v:0n$}"));
            }
        }
    }
    out
}

fn parse_time(pattern: &str, text: &str) -> Option<i64> {
    let (mut y, mut mo, mut d, mut h, mut mi, mut s) = (1970i64, 1u32, 1u32, 0i64, 0i64, 0i64);
    let mut rest = text;
    for t in tokens(pattern) {
        match t {
            Token::Literal(l) => rest = rest.strip_prefix(l)?,
            Token::Field(c, n) => {
                let digits = rest.get(..n)?;
                if !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let v: i64 = digits.parse().ok()?;
                rest = &rest[n..];
                match c {
                    'y' | 'Y' => y = v,
                    'M' => mo = u32::try_from(v).ok().filter(|m| (1..=12).contains(m))?,
                    'd' => d = u32::try_from(v).ok().filter(|d| (1..=31).contains(d))?,
                    'H' if v < 24 => h = v,
                    'm' if v < 60 => mi = v,
                    's' if v < 60 => s = v,
                    _ => return None,
                }
            }
        }
    }
    if !rest.is_empty() {
        return None;
    }
    let days = days_from_civil(y, mo, d);
    if civil_from_days(days) != (y, mo, d) {
        return None; // e.g. February 30th
    }
    Some(days * DAY as i64 + ((h * 60 + mi) * 60 + s) * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_days_round_trip_across_centuries_and_leap_days() {
        for days in (-800_000..800_000).step_by(997) {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(days_from_civil(2000, 2, 29)), (2000, 2, 29));
        assert_eq!(
            civil_from_days(days_from_civil(2100, 3, 1) - 1),
            (2100, 2, 28)
        );
    }

    #[test]
    fn names_parse_back_with_an_epoch_the_pattern_cannot_show() {
        let rc = RollCycle::TEST_HOURLY;
        for epoch in [0, 1000, 59 * 60 * 1000 + 999] {
            for cycle in [0, 1, 72, 99_999] {
                let name = rc.file_name(cycle, epoch);
                assert_eq!(
                    rc.parse_file_name(&name, epoch),
                    Some(cycle),
                    "{epoch} {name}"
                );
            }
        }
    }

    #[test]
    fn patterns_tokenise_quotes_and_reject_impossible_dates() {
        assert_eq!(
            format_time("yyyy-MM-dd'T'HH:mm:ss", 1_000),
            "1970-01-01T00:00:01"
        );
        assert_eq!(
            parse_time("yyyyMMdd", "20240229"),
            Some(19_782 * DAY as i64)
        );
        assert_eq!(parse_time("yyyyMMdd", "20230229"), None);
        assert_eq!(parse_time("yyyyMMdd-HH", "20230101-24"), None);
        assert_eq!(parse_time("yyyyMMdd'X'", "20230101"), None);
        assert_eq!(parse_time("yyyyMMdd", "2023010a"), None);
    }
}
