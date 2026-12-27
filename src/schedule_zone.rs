//! The time zone of a cron schedule: a fixed offset, or a zone of the system's
//! time zone database (the TZif files of RFC 8536 under `/usr/share/zoneinfo`).
//!
//! Nothing is bundled: a zone name is understood where the operating system
//! carries the database, and refused with the reason where it does not.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};

use crate::datetime::{civil_from_days, days_from_civil, parse_offset};
use crate::model::{Error, Result};

pub const ZONE_DIR: &str = "/usr/share/zoneinfo";
const MAX_NAME: usize = 64;
const MAX_FILE: u64 = 256 * 1024;
/// More entries than any real zone file has; keeps the arithmetic small.
const MAX_COUNT: usize = 100_000;
const MAX_CACHED: usize = 64;
/// No zone is further from UTC than this.
const MAX_OFFSET: i32 = 26 * 3_600;
const DAY: i64 = 86_400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Zone {
    /// Seconds east of UTC, all year.
    Fixed(i32),
    Named(Arc<Rules>),
}

/// What a zone file says: each change of offset, and the rule after the last.
#[derive(Debug, PartialEq, Eq)]
pub struct Rules {
    first: i32,
    changes: Vec<(i64, i32)>,
    tail: Option<Tail>,
}

#[derive(Debug, PartialEq, Eq)]
struct Tail {
    standard: i32,
    daylight: Option<Daylight>,
}

#[derive(Debug, PartialEq, Eq)]
struct Daylight {
    offset: i32,
    start: Mark,
    end: Mark,
}

/// A day of the year and the local second of that day.
#[derive(Debug, PartialEq, Eq)]
struct Mark {
    day: Day,
    seconds: i32,
}

#[derive(Debug, PartialEq, Eq)]
enum Day {
    /// `Jn`: 1 to 365, 29 February never counted.
    Julian(u32),
    /// `n`: 0 to 365, 29 February counted.
    Zero(u32),
    /// `Mm.w.d`: the `week`th `weekday` of the month, 5 meaning the last.
    Month { month: u32, week: u32, weekday: u32 },
}

impl Zone {
    pub const UTC: Zone = Zone::Fixed(0);

    /// Seconds east of UTC at an instant given in seconds.
    pub fn offset_at(&self, at: i64) -> i32 {
        match self {
            Self::Fixed(offset) => *offset,
            Self::Named(rules) => rules.offset_at(at),
        }
    }
}

/// Reads `UTC`, a fixed offset such as `-03:00`, or a zone name such as
/// `America/Sao_Paulo`.
pub fn zone(name: &str) -> Result<Zone> {
    if let Some(minutes) = parse_offset(name) {
        return Ok(Zone::Fixed(minutes * 60));
    }
    if !valid_name(name) {
        return Err(Error::Invalid(format!(
            "time zone `{}` is not a zone name such as America/Sao_Paulo or an offset such as -03:00",
            name.chars().take(MAX_NAME).collect::<String>()
        )));
    }
    Ok(Zone::Named(cached(name)?))
}

/// A path under the database and nothing else: letters, digits, `_`, `-` and
/// `+` in each part. `right/…` counts leap seconds and is not read.
fn valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME
        && name.starts_with(|first: char| first.is_ascii_alphabetic())
        && !name.starts_with("right/")
        && name.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'+'))
        })
}

fn cached(name: &str) -> Result<Arc<Rules>> {
    static ZONES: OnceLock<Mutex<HashMap<String, Arc<Rules>>>> = OnceLock::new();
    let zones = ZONES.get_or_init(Default::default);
    if let Some(found) = zones.lock().ok().and_then(|held| held.get(name).cloned()) {
        return Ok(found);
    }
    let rules = Arc::new(read(name)?);
    if let Ok(mut held) = zones.lock() {
        if held.len() >= MAX_CACHED {
            held.clear();
        }
        held.insert(name.to_owned(), rules.clone());
    }
    Ok(rules)
}

fn read(name: &str) -> Result<Rules> {
    let missing = || {
        Error::Invalid(format!(
            "time zone `{name}` is not in this system's time zone database ({ZONE_DIR}); use an offset such as -03:00"
        ))
    };
    let path = std::path::Path::new(ZONE_DIR).join(name);
    let file = std::fs::File::open(&path).map_err(|_| missing())?;
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Err(missing());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| missing())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(missing());
    }
    parse_tzif(&bytes).ok_or_else(|| {
        Error::Invalid(format!(
            "time zone `{name}` cannot be read from this system's time zone database"
        ))
    })
}

fn parse_tzif(bytes: &[u8]) -> Option<Rules> {
    // magic, version, 15 unused bytes, then six counts.
    let header = |at: usize| -> Option<(u8, [usize; 6])> {
        let block = bytes.get(at..at.checked_add(44)?)?;
        if &block[..4] != b"TZif" {
            return None;
        }
        let mut counts = [0usize; 6];
        for (index, count) in counts.iter_mut().enumerate() {
            let field = block.get(20 + index * 4..24 + index * 4)?;
            *count = u32::from_be_bytes(field.try_into().ok()?) as usize;
            if *count > MAX_COUNT {
                return None;
            }
        }
        Some((block[4], counts))
    };
    let (version, [isut, isstd, leap, time, types, chars]) = header(0)?;
    if version < b'2' {
        return None;
    }
    // The first block holds 32-bit times; the second one is read.
    let second = 44 + time * 5 + types * 6 + chars + leap * 8 + isstd + isut;
    let (_, [isut, isstd, leap, time, types, chars]) = header(second)?;
    if leap != 0 || types == 0 {
        return None;
    }
    let mut at = second + 44;
    let times = bytes.get(at..at + time * 8)?;
    at += time * 8;
    let indexes = bytes.get(at..at + time)?;
    at += time;
    let infos = bytes.get(at..at + types * 6)?;
    at += types * 6 + chars + isstd + isut;
    let footer = std::str::from_utf8(bytes.get(at..)?).ok()?;

    let offset_of = |index: usize| -> Option<i32> {
        let field = infos.get(index * 6..index * 6 + 4)?;
        let offset = i32::from_be_bytes(field.try_into().ok()?);
        (offset.abs() <= MAX_OFFSET).then_some(offset)
    };
    let mut changes = Vec::with_capacity(time);
    for index in 0..time {
        let when = i64::from_be_bytes(times.get(index * 8..index * 8 + 8)?.try_into().ok()?);
        if changes.last().is_some_and(|(last, _)| *last >= when) {
            return None;
        }
        changes.push((when, offset_of(usize::from(*indexes.get(index)?))?));
    }
    let rule = footer.strip_prefix('\n')?.strip_suffix('\n')?;
    let tail = if rule.is_empty() {
        None
    } else {
        Some(parse_tail(rule)?)
    };
    Some(Rules {
        first: offset_of(0)?,
        changes,
        tail,
    })
}

impl Rules {
    fn offset_at(&self, at: i64) -> i32 {
        let passed = self.changes.partition_point(|(when, _)| *when <= at);
        if passed == self.changes.len()
            && let Some(tail) = &self.tail
        {
            return tail.offset_at(at);
        }
        match passed {
            0 => self.first,
            passed => self.changes[passed - 1].1,
        }
    }
}

impl Tail {
    fn offset_at(&self, at: i64) -> i32 {
        let Some(daylight) = &self.daylight else {
            return self.standard;
        };
        let (year, _, _) = civil_from_days((at + i64::from(self.standard)).div_euclid(DAY));
        let start = daylight.start.local_second(year) - i64::from(self.standard);
        let end = daylight.end.local_second(year) - i64::from(daylight.offset);
        // South of the equator the daylight months run over the new year.
        let on = if start <= end {
            (start..end).contains(&at)
        } else {
            !(end..start).contains(&at)
        };
        if on { daylight.offset } else { self.standard }
    }
}

impl Mark {
    /// The second of the change in `year`, on the local clock.
    fn local_second(&self, year: i64) -> i64 {
        let new_year = days_from_civil(year, 1, 1);
        let leap = days_from_civil(year, 3, 1) - days_from_civil(year, 2, 1) == 29;
        let day = match self.day {
            Day::Julian(day) => new_year + i64::from(day) - 1 + i64::from(leap && day >= 60),
            Day::Zero(day) => new_year + i64::from(day),
            Day::Month {
                month,
                week,
                weekday,
            } => {
                let first = days_from_civil(year, month, 1);
                let next = if month == 12 {
                    days_from_civil(year + 1, 1, 1)
                } else {
                    days_from_civil(year, month + 1, 1)
                };
                // 1970-01-01 was a Thursday, day 4 of a week that starts on Sunday.
                let first_weekday = (first + 4).rem_euclid(7);
                let mut day = first
                    + (i64::from(weekday) - first_weekday).rem_euclid(7)
                    + (i64::from(week) - 1) * 7;
                while day >= next {
                    day -= 7;
                }
                day
            }
        };
        day * DAY + i64::from(self.seconds)
    }
}

/// The rule after the last change, in the form of a POSIX `TZ` value:
/// `EST5EDT,M3.2.0,M11.1.0`, `<-03>3`.
fn parse_tail(text: &str) -> Option<Tail> {
    let mut rest = text;
    name(&mut rest)?;
    // POSIX counts hours west of UTC.
    let standard = -clock(&mut rest)?;
    if rest.is_empty() {
        return Some(Tail {
            standard,
            daylight: None,
        });
    }
    name(&mut rest)?;
    let offset = if rest.starts_with(',') {
        standard + 3_600
    } else {
        -clock(&mut rest)?
    };
    let (start, end) = rest.strip_prefix(',')?.split_once(',')?;
    if standard.abs() > MAX_OFFSET || offset.abs() > MAX_OFFSET {
        return None;
    }
    Some(Tail {
        standard,
        daylight: Some(Daylight {
            offset,
            start: mark(start)?,
            end: mark(end)?,
        }),
    })
}

/// Takes a zone abbreviation off the front: letters, or anything in `<…>`.
fn name(rest: &mut &str) -> Option<()> {
    if let Some(quoted) = rest.strip_prefix('<') {
        let end = quoted.find('>')?;
        *rest = &quoted[end + 1..];
        return Some(());
    }
    let end = rest
        .find(|ch: char| !ch.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    if end < 3 {
        return None;
    }
    *rest = &rest[end..];
    Some(())
}

/// Takes `[+-]h[:mm[:ss]]` off the front, as seconds.
fn clock(rest: &mut &str) -> Option<i32> {
    let (sign, text) = match rest.as_bytes().first()? {
        b'-' => (-1, &rest[1..]),
        b'+' => (1, &rest[1..]),
        _ => (1, *rest),
    };
    let end = text
        .find(|ch: char| !(ch.is_ascii_digit() || ch == ':'))
        .unwrap_or(text.len());
    let mut parts = text[..end].split(':');
    let mut part = |limit: i32| -> Option<i32> {
        match parts.next() {
            Some(digits) if !digits.is_empty() && digits.len() <= 3 => {
                digits.parse().ok().filter(|value| *value <= limit)
            }
            Some(_) => None,
            None => Some(0),
        }
    };
    let (hours, minutes, seconds) = (part(167)?, part(59)?, part(59)?);
    if parts.next().is_some() {
        return None;
    }
    *rest = &text[end..];
    Some(sign * (hours * 3_600 + minutes * 60 + seconds))
}

fn mark(text: &str) -> Option<Mark> {
    let (day, seconds) = match text.split_once('/') {
        Some((day, time)) => {
            let mut time = time;
            let seconds = clock(&mut time)?;
            if !time.is_empty() {
                return None;
            }
            (day, seconds)
        }
        None => (text, 2 * 3_600),
    };
    let number = |text: &str, range: std::ops::RangeInclusive<u32>| -> Option<u32> {
        let plain = !text.is_empty() && text.len() <= 3 && text.bytes().all(|b| b.is_ascii_digit());
        text.parse()
            .ok()
            .filter(|value| plain && range.contains(value))
    };
    let day = if let Some(rule) = day.strip_prefix('M') {
        let mut parts = rule.split('.');
        let day = Day::Month {
            month: number(parts.next()?, 1..=12)?,
            week: number(parts.next()?, 1..=5)?,
            weekday: number(parts.next()?, 0..=6)?,
        };
        if parts.next().is_some() {
            return None;
        }
        day
    } else if let Some(julian) = day.strip_prefix('J') {
        Day::Julian(number(julian, 1..=365)?)
    } else {
        Day::Zero(number(day, 0..=365)?)
    };
    Some(Mark { day, seconds })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: i64, month: u32, day: u32, hour: i64, minute: i64) -> i64 {
        days_from_civil(year, month, day) * DAY + hour * 3_600 + minute * 60
    }

    fn rules(text: &str) -> Zone {
        Zone::Named(Arc::new(Rules {
            first: 0,
            changes: Vec::new(),
            tail: Some(parse_tail(text).expect(text)),
        }))
    }

    #[test]
    fn a_rule_gives_the_offset_on_each_side_of_its_changes() {
        // New York: daylight time from the second Sunday of March, 02:00,
        // to the first Sunday of November, 02:00.
        let new_york = rules("EST5EDT,M3.2.0,M11.1.0");
        assert_eq!(new_york.offset_at(at(2027, 1, 15, 12, 0)), -5 * 3_600);
        assert_eq!(new_york.offset_at(at(2027, 3, 14, 6, 59)), -5 * 3_600);
        assert_eq!(new_york.offset_at(at(2027, 3, 14, 7, 0)), -4 * 3_600);
        assert_eq!(new_york.offset_at(at(2027, 11, 7, 5, 59)), -4 * 3_600);
        assert_eq!(new_york.offset_at(at(2027, 11, 7, 6, 0)), -5 * 3_600);
        // Lisbon: the last Sunday of March at 01:00 to the last of October at 02:00.
        let lisbon = rules("WET0WEST,M3.5.0/1,M10.5.0");
        assert_eq!(lisbon.offset_at(at(2027, 3, 28, 0, 59)), 0);
        assert_eq!(lisbon.offset_at(at(2027, 3, 28, 1, 0)), 3_600);
        assert_eq!(lisbon.offset_at(at(2027, 10, 31, 0, 59)), 3_600);
        assert_eq!(lisbon.offset_at(at(2027, 10, 31, 1, 0)), 0);
        // Sydney: the daylight months run over the new year.
        let sydney = rules("AEST-10AEDT,M10.1.0,M4.1.0/3");
        assert_eq!(sydney.offset_at(at(2027, 1, 1, 0, 0)), 11 * 3_600);
        assert_eq!(sydney.offset_at(at(2027, 7, 1, 0, 0)), 10 * 3_600);
        assert_eq!(sydney.offset_at(at(2027, 12, 31, 23, 0)), 11 * 3_600);
        // No daylight time, and a name written in brackets.
        assert_eq!(rules("<-03>3").offset_at(at(2027, 6, 1, 0, 0)), -3 * 3_600);
        assert_eq!(rules("IST-5:30").offset_at(0), 5 * 3_600 + 1_800);
        // Days by number, with and without 29 February.
        let numbered = rules("AAA0BBB,J60/0,300/0");
        assert_eq!(numbered.offset_at(at(2028, 2, 29, 12, 0)), 0);
        assert_eq!(numbered.offset_at(at(2028, 3, 1, 0, 0)), 3_600);
        assert_eq!(numbered.offset_at(at(2028, 10, 26, 22, 59)), 3_600);
        assert_eq!(numbered.offset_at(at(2028, 10, 26, 23, 0)), 0);
    }

    #[test]
    fn what_is_not_a_rule_is_not_read() {
        for text in [
            "",
            "ES5",
            "EST",
            "EST5EDT",
            "EST5EDT,M3.2.0",
            "EST5EDT,M13.2.0,M11.1.0",
            "EST5EDT,M3.6.0,M11.1.0",
            "EST5EDT,M3.2.7,M11.1.0",
            "EST5EDT,J0,M11.1.0",
            "EST5EDT,366,M11.1.0",
            "EST5EDT,M3.2.0/200,M11.1.0",
            "EST5EDT,M3.2.0/2x,M11.1.0",
            "EST5:60",
            "<EST5",
        ] {
            assert!(parse_tail(text).is_none(), "{text}");
        }
    }

    #[test]
    fn only_a_name_under_the_database_is_looked_up() {
        for name in [
            "../etc/passwd",
            "/etc/passwd",
            "America/../../etc/passwd",
            "America//Sao_Paulo",
            "America/Sao Paulo",
            "right/UTC",
            "",
            ".",
            "9zone",
        ] {
            assert!(!valid_name(name), "{name}");
            assert!(matches!(zone(name), Err(Error::Invalid(_))), "{name}");
        }
        assert!(valid_name("America/Argentina/Buenos_Aires") && valid_name("Etc/GMT+3"));
        let missing = zone("Nowhere/Missing").unwrap_err().to_string();
        assert!(
            missing.contains("not in this system's time zone database"),
            "{missing}"
        );
        // Other files of the database are not zone names.
        assert!(zone("tzdata.zi").is_err() && zone("zone.tab").is_err());
        assert_eq!(zone("UTC").unwrap(), Zone::UTC);
        assert_eq!(zone("-03:00").unwrap(), Zone::Fixed(-3 * 3_600));
        assert_eq!(zone("+0530").unwrap(), Zone::Fixed(5 * 3_600 + 1_800));
    }

    #[test]
    fn the_systems_database_is_read() {
        // Brazil stopped changing its clocks in 2019.
        let sao_paulo = zone("America/Sao_Paulo").unwrap();
        assert_eq!(sao_paulo.offset_at(at(2018, 12, 1, 12, 0)), -2 * 3_600);
        assert_eq!(sao_paulo.offset_at(at(2027, 1, 1, 12, 0)), -3 * 3_600);
        assert_eq!(sao_paulo.offset_at(at(2027, 7, 1, 12, 0)), -3 * 3_600);
        let new_york = zone("America/New_York").unwrap();
        assert_eq!(new_york.offset_at(at(2000, 7, 1, 12, 0)), -4 * 3_600);
        assert_eq!(new_york.offset_at(at(2027, 3, 14, 6, 59)), -5 * 3_600);
        assert_eq!(new_york.offset_at(at(2027, 3, 14, 7, 0)), -4 * 3_600);
        assert_eq!(new_york.offset_at(at(2040, 12, 1, 12, 0)), -5 * 3_600);
        assert_eq!(
            zone("Asia/Kolkata")
                .unwrap()
                .offset_at(at(2027, 1, 1, 0, 0)),
            19_800
        );
        assert_eq!(zone("Etc/GMT+3").unwrap().offset_at(0), -3 * 3_600);
        // Read once, then kept.
        assert_eq!(zone("America/New_York").unwrap(), new_york);
    }

    #[test]
    fn a_damaged_file_is_refused_and_not_guessed_at() {
        let whole = std::fs::read(format!("{ZONE_DIR}/America/New_York")).unwrap();
        assert!(parse_tzif(&whole).is_some());
        for cut in [0, 3, 43, 44, 100, whole.len() / 2, whole.len() - 1] {
            assert!(parse_tzif(&whole[..cut]).is_none(), "cut at {cut}");
        }
        let mut wrong = whole.clone();
        wrong[0] = b'X';
        assert!(parse_tzif(&wrong).is_none());
        let mut old = whole.clone();
        old[4] = 0;
        assert!(parse_tzif(&old).is_none());
        // A count far past the end of the file.
        let mut huge = whole;
        huge[32..36].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(parse_tzif(&huge).is_none());
    }
}
