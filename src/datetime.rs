//! Calendar arithmetic for the transform node's date operations.
//!
//! A moment is an instant plus an offset from UTC in minutes. The offset is
//! fixed for the arithmetic here; a caller that works in a time zone reads
//! the zone's offset for the instant (`in_zone`) and puts the result of a
//! calendar step back on the zone's clock (`on_clock_of`).

use crate::schedule_zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const DAY_MS: i64 = 86_400_000;
const MAX_OFFSET_MINUTES: i32 = 18 * 60;
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// An instant (milliseconds since 1970-01-01T00:00:00Z) and the offset from
/// UTC, in minutes east, that it is read and written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    pub millis: i64,
    pub offset: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateUnit {
    #[serde(alias = "seconds")]
    Second,
    #[serde(alias = "minutes")]
    Minute,
    #[serde(alias = "hours")]
    Hour,
    #[serde(alias = "days")]
    Day,
    #[serde(alias = "weeks")]
    Week,
    #[serde(alias = "months")]
    Month,
    #[serde(alias = "years")]
    Year,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatePart {
    Year,
    Quarter,
    Month,
    Week,
    Day,
    DayOfYear,
    Weekday,
    Hour,
    Minute,
    Second,
    Millisecond,
    Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rounding {
    Down,
    Up,
    Nearest,
}

/// The calendar fields of a moment in its own offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fields {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    milli: u32,
}

fn leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub(crate) fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if leap(year) => 29,
        _ => 28,
    }
}

/// The first millisecond of the calendar month, in UTC, that `now_ms` is in.
pub fn month_start_ms(now_ms: i64) -> i64 {
    const DAY_MS: i64 = 86_400_000;
    let (year, month, _) = civil_from_days(now_ms.div_euclid(DAY_MS));
    days_from_civil(year, month, 1) * DAY_MS
}

/// Days since 1970-01-01 of a date in the proleptic Gregorian calendar.
pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let shifted = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let doy = (153 * shifted + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn in_range(year: i64) -> bool {
    (1..=9_999).contains(&year)
}

impl Moment {
    fn local(self) -> i64 {
        self.millis + i64::from(self.offset) * 60_000
    }

    fn fields(self) -> Fields {
        let local = self.local();
        let (year, month, day) = civil_from_days(local.div_euclid(DAY_MS));
        let rest = local.rem_euclid(DAY_MS);
        Fields {
            year,
            month,
            day,
            hour: (rest / 3_600_000) as u32,
            minute: (rest / 60_000 % 60) as u32,
            second: (rest / 1_000 % 60) as u32,
            milli: (rest % 1_000) as u32,
        }
    }

    fn from_fields(fields: Fields, offset: i32) -> Option<Self> {
        if !in_range(fields.year) {
            return None;
        }
        let days = days_from_civil(fields.year, fields.month, fields.day);
        let local = days * DAY_MS
            + i64::from(fields.hour) * 3_600_000
            + i64::from(fields.minute) * 60_000
            + i64::from(fields.second) * 1_000
            + i64::from(fields.milli);
        Some(Self {
            millis: local - i64::from(offset) * 60_000,
            offset,
        })
    }

    fn checked(self) -> Option<Self> {
        in_range(self.fields().year).then_some(self)
    }

    /// Monday is 1 and Sunday is 7.
    fn weekday(self) -> u32 {
        // 1970-01-01 was a Thursday.
        ((self.local().div_euclid(DAY_MS) + 3).rem_euclid(7) + 1) as u32
    }

    fn day_of_year(self) -> u32 {
        let fields = self.fields();
        (days_from_civil(fields.year, fields.month, fields.day)
            - days_from_civil(fields.year, 1, 1)
            + 1) as u32
    }

    /// The ISO 8601 week number: weeks start on Monday and week 1 holds the
    /// year's first Thursday.
    fn iso_week(self) -> u32 {
        let year = self.fields().year;
        let week = (i64::from(self.day_of_year()) - i64::from(self.weekday()) + 10) / 7;
        let weeks_in = |year: i64| {
            let jan1 = (days_from_civil(year, 1, 1) + 3).rem_euclid(7) + 1;
            if jan1 == 4 || (jan1 == 3 && leap(year)) {
                53
            } else {
                52
            }
        };
        if week < 1 {
            weeks_in(year - 1) as u32
        } else if week > weeks_in(year) {
            1
        } else {
            week as u32
        }
    }

    pub fn with_offset(self, offset: i32) -> Self {
        Self { offset, ..self }
    }

    /// The same instant, read on the clock of `zone`.
    pub fn in_zone(self, zone: &Zone) -> Self {
        Self {
            offset: zone_minutes(zone, self.millis),
            ..self
        }
    }

    /// The instant at which the clock of `zone` shows what this moment shows
    /// in its own offset: the result of a calendar step, put back on the
    /// zone's clock. A time that clock skips moves ahead by the skip; a time
    /// it shows twice stays on the side of the change it came from.
    pub fn on_clock_of(self, zone: &Zone) -> Self {
        let wall = self.local();
        let at = |offset: i32| wall - i64::from(offset) * 60_000;
        let first = zone_minutes(zone, self.millis);
        let landed = zone_minutes(zone, at(first));
        let (millis, offset) = if landed == first {
            (at(first), first)
        } else if zone_minutes(zone, at(landed)) == landed {
            (at(landed), landed)
        } else {
            // The clock never shows this time: the later of the two readings
            // is the one past the change.
            let millis = at(first.min(landed));
            (millis, zone_minutes(zone, millis))
        };
        Self { millis, offset }
    }
}

/// The offset of `zone` at an instant, in whole minutes.
fn zone_minutes(zone: &Zone, millis: i64) -> i32 {
    zone.offset_at(millis.div_euclid(1_000)) / 60
}

pub fn now() -> Moment {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    Moment { millis, offset: 0 }
}

/// Reads `Z`, `UTC`, `+03:00`, `-0300` or `+03` as minutes east of UTC.
pub fn parse_offset(text: &str) -> Option<i32> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("z") || text.eq_ignore_ascii_case("utc") {
        return Some(0);
    }
    let (sign, rest) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => return None,
    };
    let digits: String = rest.chars().filter(|ch| *ch != ':').collect();
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) || rest.matches(':').count() > 1 {
        return None;
    }
    let (hours, minutes) = match digits.len() {
        2 => (digits.parse::<i32>().ok()?, 0),
        4 => (
            digits[..2].parse::<i32>().ok()?,
            digits[2..].parse::<i32>().ok()?,
        ),
        _ => return None,
    };
    let total = hours * 60 + minutes;
    (minutes < 60 && total <= MAX_OFFSET_MINUTES).then_some(sign * total)
}

fn digits(text: &str, len: usize) -> Option<u32> {
    (text.len() == len && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// Reads `2026-03-01`, `2026-03-01T12:30`, `2026-03-01 12:30:45.250-03:00`
/// and the like. A text without an offset is read as UTC.
pub fn parse_text(text: &str) -> Option<Moment> {
    let text = text.trim();
    if !text.is_ascii() || text.len() < 10 {
        return None;
    }
    let (date, rest) = text.split_at(10);
    let mut parts = date.split('-');
    let year = i64::from(digits(parts.next()?, 4)?);
    let month = digits(parts.next()?, 2)?;
    let day = digits(parts.next()?, 2)?;
    if parts.next().is_some()
        || !in_range(year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
    {
        return None;
    }
    let mut fields = Fields {
        year,
        month,
        day,
        hour: 0,
        minute: 0,
        second: 0,
        milli: 0,
    };
    if rest.is_empty() {
        return Moment::from_fields(fields, 0);
    }
    let rest = rest
        .strip_prefix('T')
        .or_else(|| rest.strip_prefix('t'))
        .or_else(|| rest.strip_prefix(' '))?;
    let zone_at = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (clock, zone) = rest.split_at(zone_at);
    let offset = if zone.is_empty() {
        0
    } else {
        parse_offset(zone)?
    };
    let (clock, fraction) = match clock.split_once('.') {
        Some((clock, fraction)) => (clock, Some(fraction)),
        None => (clock, None),
    };
    let mut pieces = clock.split(':');
    fields.hour = digits(pieces.next()?, 2)?;
    fields.minute = digits(pieces.next()?, 2)?;
    fields.second = match pieces.next() {
        Some(second) => digits(second, 2)?,
        None => 0,
    };
    if pieces.next().is_some() || fields.hour > 23 || fields.minute > 59 || fields.second > 59 {
        return None;
    }
    if let Some(fraction) = fraction {
        if fraction.is_empty()
            || fraction.len() > 9
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
            || clock.matches(':').count() != 2
        {
            return None;
        }
        let padded = format!("{fraction:0<3}");
        fields.milli = padded[..3].parse().ok()?;
    }
    Moment::from_fields(fields, offset)
}

/// Reads a date from a payload value: a text as [`parse_text`] reads it, or a
/// number of seconds since 1970 (milliseconds when it is too large to be seconds).
pub fn parse(value: &Value) -> Option<Moment> {
    match value {
        Value::String(text) => parse_text(text),
        Value::Number(number) => {
            let raw = number.as_f64()?;
            if !raw.is_finite() {
                return None;
            }
            let millis = if raw.abs() < 100_000_000_000.0 {
                (raw * 1_000.0).round()
            } else {
                raw.round()
            };
            Moment {
                millis: millis as i64,
                offset: 0,
            }
            .checked()
        }
        _ => None,
    }
}

fn offset_text(offset: i32, colon: bool) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let (hours, minutes) = (offset.abs() / 60, offset.abs() % 60);
    if colon {
        format!("{sign}{hours:02}:{minutes:02}")
    } else {
        format!("{sign}{hours:02}{minutes:02}")
    }
}

/// `2026-03-01T12:30:45Z`, with milliseconds only when there are some and the
/// offset written out when it is not UTC.
pub fn to_iso(moment: Moment) -> String {
    let f = moment.fields();
    let mut text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        f.year, f.month, f.day, f.hour, f.minute, f.second
    );
    if f.milli != 0 {
        text.push_str(&format!(".{:03}", f.milli));
    }
    if moment.offset == 0 {
        text.push('Z');
    } else {
        text.push_str(&offset_text(moment.offset, true));
    }
    text
}

/// Writes a moment with a pattern of tokens: `yyyy yy MMMM MMM MM M dd d EEEE
/// EEE HH H hh h a mm m ss s SSS ZZ ZZZ X x`. Text between single quotes is
/// copied as it is (two quotes make one); any other character stands for
/// itself, so words must be quoted or their token letters are replaced. Names
/// are English.
pub fn format(moment: Moment, pattern: &str) -> String {
    const TOKENS: [&str; 24] = [
        "yyyy", "MMMM", "EEEE", "MMM", "EEE", "SSS", "ZZZ", "yy", "MM", "dd", "HH", "hh", "mm",
        "ss", "ZZ", "M", "d", "H", "h", "m", "s", "a", "X", "x",
    ];
    let f = moment.fields();
    let hour12 = match f.hour % 12 {
        0 => 12,
        hour => hour,
    };
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut rest = pattern;
    while let Some(first) = rest.chars().next() {
        if first == '\'' {
            let mut body = &rest[1..];
            if let Some(after) = body.strip_prefix('\'') {
                // Two quotes outside quoted text are one quote.
                out.push('\'');
                rest = after;
                continue;
            }
            loop {
                match body.find('\'') {
                    // Two quotes inside quoted text are one quote, and the text goes on.
                    Some(end) if body[end + 1..].starts_with('\'') => {
                        out.push_str(&body[..=end]);
                        body = &body[end + 2..];
                    }
                    Some(end) => {
                        out.push_str(&body[..end]);
                        rest = &body[end + 1..];
                        break;
                    }
                    None => {
                        out.push_str(body);
                        rest = "";
                        break;
                    }
                }
            }
            continue;
        }
        let Some(token) = TOKENS.iter().find(|token| rest.starts_with(**token)) else {
            out.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        };
        let piece = match *token {
            "yyyy" => format!("{:04}", f.year),
            "yy" => format!("{:02}", f.year % 100),
            "MMMM" => MONTHS[f.month as usize - 1].to_owned(),
            "MMM" => MONTHS[f.month as usize - 1][..3].to_owned(),
            "MM" => format!("{:02}", f.month),
            "M" => f.month.to_string(),
            "dd" => format!("{:02}", f.day),
            "d" => f.day.to_string(),
            "EEEE" => WEEKDAYS[moment.weekday() as usize - 1].to_owned(),
            "EEE" => WEEKDAYS[moment.weekday() as usize - 1][..3].to_owned(),
            "HH" => format!("{:02}", f.hour),
            "H" => f.hour.to_string(),
            "hh" => format!("{hour12:02}"),
            "h" => hour12.to_string(),
            "a" => if f.hour < 12 { "AM" } else { "PM" }.to_owned(),
            "mm" => format!("{:02}", f.minute),
            "m" => f.minute.to_string(),
            "ss" => format!("{:02}", f.second),
            "s" => f.second.to_string(),
            "SSS" => format!("{:03}", f.milli),
            "ZZZ" => offset_text(moment.offset, false),
            "ZZ" => offset_text(moment.offset, true),
            "X" => moment.millis.div_euclid(1_000).to_string(),
            _ => moment.millis.to_string(),
        };
        out.push_str(&piece);
        rest = &rest[token.len()..];
    }
    out
}

fn unit_millis(unit: DateUnit) -> Option<i64> {
    Some(match unit {
        DateUnit::Second => 1_000,
        DateUnit::Minute => 60_000,
        DateUnit::Hour => 3_600_000,
        DateUnit::Day => DAY_MS,
        DateUnit::Week => 7 * DAY_MS,
        DateUnit::Month | DateUnit::Year => return None,
    })
}

fn add_months(moment: Moment, months: i64) -> Option<Moment> {
    let mut fields = moment.fields();
    let index = fields
        .year
        .checked_mul(12)?
        .checked_add(i64::from(fields.month) - 1)?
        .checked_add(months)?;
    fields.year = index.div_euclid(12);
    fields.month = index.rem_euclid(12) as u32 + 1;
    if !in_range(fields.year) {
        return None;
    }
    // 31 January plus a month is the last day of February.
    fields.day = fields.day.min(days_in_month(fields.year, fields.month));
    Moment::from_fields(fields, moment.offset)
}

/// Adds `amount` units (negative subtracts). Months and years move the
/// calendar date and keep the time of day; a day that the target month does
/// not have becomes its last day.
pub fn add(moment: Moment, amount: i64, unit: DateUnit) -> Option<Moment> {
    match unit_millis(unit) {
        Some(step) => Moment {
            millis: moment.millis.checked_add(amount.checked_mul(step)?)?,
            offset: moment.offset,
        }
        .checked(),
        None if unit == DateUnit::Month => add_months(moment, amount),
        None => add_months(moment, amount.checked_mul(12)?),
    }
}

/// `add`, then read on the clock of `zone`: an hour or less is that long, and
/// a day or more keeps the time of day the zone's clock showed, across a
/// change of its offset too.
pub fn add_in(moment: Moment, amount: i64, unit: DateUnit, zone: &Zone) -> Option<Moment> {
    let moved = add(moment.in_zone(zone), amount, unit)?;
    Some(match unit {
        DateUnit::Second | DateUnit::Minute | DateUnit::Hour => moved.in_zone(zone),
        _ => moved.on_clock_of(zone),
    })
}

/// `end - start` in the unit. Seconds to weeks may have a fraction; months and
/// years are whole calendar steps, counted in the start's offset.
pub fn diff(start: Moment, end: Moment, unit: DateUnit) -> Value {
    if let Some(step) = unit_millis(unit) {
        let span = end.millis - start.millis;
        return if span % step == 0 {
            json!(span / step)
        } else {
            json!(span as f64 / step as f64)
        };
    }
    calendar_diff(start, end.with_offset(start.offset), unit, |months| {
        add_months(start, months)
    })
}

/// In an explicit zone, months and years are complete calendar steps on
/// that clock, including changes of offset. Smaller units remain elapsed
/// durations, exactly as in `diff` (one day is 24 hours).
pub fn diff_in(start: Moment, end: Moment, unit: DateUnit, zone: &Zone) -> Value {
    if unit_millis(unit).is_some() {
        return diff(start, end, unit);
    }
    calendar_diff(start.in_zone(zone), end.in_zone(zone), unit, |months| {
        add_in(start, months, DateUnit::Month, zone)
    })
}

fn calendar_diff(
    start: Moment,
    end: Moment,
    unit: DateUnit,
    move_months: impl Fn(i64) -> Option<Moment>,
) -> Value {
    let (a, b) = (start.fields(), end.fields());
    let mut months = (b.year - a.year) * 12 + i64::from(b.month) - i64::from(a.month);
    // Step back when the last month is not complete.
    let reached = |months: i64| move_months(months).map(|moment| moment.millis);
    if months > 0 && reached(months).is_some_and(|at| at > end.millis) {
        months -= 1;
    } else if months < 0 && reached(months).is_some_and(|at| at < end.millis) {
        months += 1;
    }
    json!(if unit == DateUnit::Year {
        months / 12
    } else {
        months
    })
}

pub fn extract(moment: Moment, part: DatePart) -> Value {
    let f = moment.fields();
    match part {
        DatePart::Year => json!(f.year),
        DatePart::Quarter => json!((f.month - 1) / 3 + 1),
        DatePart::Month => json!(f.month),
        DatePart::Week => json!(moment.iso_week()),
        DatePart::Day => json!(f.day),
        DatePart::DayOfYear => json!(moment.day_of_year()),
        DatePart::Weekday => json!(moment.weekday()),
        DatePart::Hour => json!(f.hour),
        DatePart::Minute => json!(f.minute),
        DatePart::Second => json!(f.second),
        DatePart::Millisecond => json!(f.milli),
        DatePart::Timestamp => json!(moment.millis.div_euclid(1_000)),
    }
}

fn start_of(moment: Moment, unit: DateUnit) -> Option<Moment> {
    let mut f = moment.fields();
    f.milli = 0;
    if unit != DateUnit::Second {
        f.second = 0;
    }
    if !matches!(unit, DateUnit::Second | DateUnit::Minute) {
        f.minute = 0;
    }
    if !matches!(unit, DateUnit::Second | DateUnit::Minute | DateUnit::Hour) {
        f.hour = 0;
    }
    match unit {
        DateUnit::Month => f.day = 1,
        DateUnit::Year => {
            f.day = 1;
            f.month = 1;
        }
        _ => {}
    }
    let start = Moment::from_fields(f, moment.offset)?;
    if unit == DateUnit::Week {
        // Weeks start on Monday.
        return add(start, 1 - i64::from(start.weekday()), DateUnit::Day);
    }
    Some(start)
}

/// Rounds to the start of a unit, in the moment's own offset. `Nearest` goes
/// up from the middle.
pub fn round(moment: Moment, unit: DateUnit, rounding: Rounding) -> Option<Moment> {
    let down = start_of(moment, unit)?;
    if down == moment {
        return Some(moment);
    }
    let up = add(down, 1, unit)?;
    Some(match rounding {
        Rounding::Down => down,
        Rounding::Up => up,
        Rounding::Nearest if moment.millis - down.millis < up.millis - moment.millis => down,
        Rounding::Nearest => up,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Moment {
        parse_text(text).unwrap_or_else(|| panic!("{text} did not parse"))
    }

    #[test]
    fn month_difference_uses_the_explicit_zones_calendar_not_its_first_offset() {
        let zone = crate::schedule_zone::zone("America/New_York").unwrap();
        let at = |text: &str| parse(&json!(text)).unwrap();
        let start = at("2026-03-07T15:00:00Z"); // 10:00 EST
        let end = at("2026-04-07T14:00:00Z"); // 10:00 EDT
        assert_eq!(diff_in(start, end, DateUnit::Month, &zone), json!(1));
        assert_eq!(diff_in(end, start, DateUnit::Month, &zone), json!(-1));
        assert_eq!(
            diff_in(start, at("2026-04-07T13:59:59Z"), DateUnit::Month, &zone),
            json!(0)
        );
        assert_eq!(diff(start, end, DateUnit::Month), json!(0));
        assert_eq!(diff_in(start, end, DateUnit::Hour, &zone), json!(743));
        assert_eq!(
            diff_in(start, end, DateUnit::Day, &zone),
            diff(start, end, DateUnit::Day)
        );
        // Fixed offsets keep the old calendar semantics.
        let fixed = crate::schedule_zone::zone("-05:00").unwrap();
        assert_eq!(diff_in(start, end, DateUnit::Month, &fixed), json!(0));
        // Year counting shares the month boundary and the leap-day clamp.
        let leap = at("2024-02-29T15:00:00Z");
        let next = at("2025-02-28T15:00:00Z");
        assert_eq!(diff_in(leap, next, DateUnit::Year, &zone), json!(1));
    }

    #[test]
    fn dates_are_read_in_the_usual_spellings_and_refused_when_they_are_not_dates() {
        assert_eq!(at("1970-01-01").millis, 0);
        assert_eq!(at("1970-01-02T00:00:00Z").millis, DAY_MS);
        assert_eq!(
            at("2026-03-01T12:30:45.250-03:00").millis,
            at("2026-03-01T15:30:45.25Z").millis
        );
        assert_eq!(
            at("2026-03-01 12:30").millis,
            at("2026-03-01T12:30:00Z").millis
        );
        assert_eq!(at("2026-03-01T12:30:45+0530").offset, 330);
        assert_eq!(at("2024-02-29").millis, at("2024-03-01").millis - DAY_MS);
        for bad in [
            "",
            "tomorrow",
            "2026-02-30",
            "2025-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-3-1",
            "2026-03-01T24:00:00Z",
            "2026-03-01T12:60:00Z",
            "2026-03-01T12:30:45+19:00",
            "2026-03-01T12:30:45 America/Recife",
            "2026-03-01X12:30",
            "0000-01-01",
            "２０２６-03-01",
        ] {
            assert!(parse_text(bad).is_none(), "{bad}");
        }
        // Numbers are seconds, or milliseconds when too large to be seconds.
        assert_eq!(parse(&json!(86_400)).unwrap().millis, DAY_MS);
        assert_eq!(
            parse(&json!(1_772_379_045_250_i64)).unwrap().millis,
            1_772_379_045_250
        );
        assert_eq!(parse(&json!(1.5)).unwrap().millis, 1_500);
        assert!(parse(&json!(true)).is_none() && parse(&json!(null)).is_none());
        assert!(parse(&json!(1e300)).is_none());
    }

    #[test]
    fn a_moment_is_written_as_it_was_read() {
        for text in [
            "2026-03-01T12:30:45Z",
            "2026-03-01T12:30:45.250-03:00",
            "1969-12-31T23:59:59Z",
            "0001-01-01T00:00:00Z",
            "9999-12-31T23:59:59.999+14:00",
            "2000-02-29T00:00:00+05:30",
        ] {
            assert_eq!(to_iso(at(text)), text);
        }
        assert_eq!(to_iso(at("2026-03-01")), "2026-03-01T00:00:00Z");
        // Every day of four centuries survives the round trip through day numbers.
        let mut days = days_from_civil(1900, 1, 1);
        let end = days_from_civil(2300, 1, 1);
        let mut previous = civil_from_days(days - 1);
        while days < end {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
            assert!(
                day == previous.2 + 1
                    || (day == 1 && previous.2 == days_in_month(previous.0, previous.1))
            );
            previous = (year, month, day);
            days += 1;
        }
    }

    #[test]
    fn patterns_write_the_parts_they_name() {
        let moment = at("2026-03-01T15:04:05.007-03:00");
        assert_eq!(format(moment, "dd/MM/yyyy HH:mm:ss"), "01/03/2026 15:04:05");
        assert_eq!(
            format(moment, "EEEE, d 'de' MMMM 'de' yyyy"),
            "Sunday, 1 de March de 2026"
        );
        assert_eq!(
            format(moment, "EEE MMM d yy, h:mm a"),
            "Sun Mar 1 26, 3:04 PM"
        );
        assert_eq!(
            format(moment, "yyyy-MM-dd'T'HH:mm:ss.SSSZZ"),
            "2026-03-01T15:04:05.007-03:00"
        );
        assert_eq!(format(moment, "ZZZ X x"), "-0300 1772388245 1772388245007");
        assert_eq!(format(moment, "'it''s' H 'o''clock"), "it's 15 o'clock");
        assert_eq!(format(at("2026-03-01T00:30:00Z"), "hh a"), "12 AM");
        // Words go between quotes: a bare letter that is a token is replaced.
        assert_eq!(format(moment, "'ação:' yyyy"), "ação: 2026");
        assert_eq!(format(moment, "às HH'h'"), "à5 15h");
        // The same instant read in another offset is another calendar day.
        assert_eq!(
            format(moment.with_offset(9 * 60), "yyyy-MM-dd HH:mm ZZ"),
            "2026-03-02 03:04 +09:00"
        );
    }

    #[test]
    fn adding_moves_the_clock_or_the_calendar() {
        let start = at("2026-01-31T10:00:00-03:00");
        assert_eq!(
            to_iso(add(start, 90, DateUnit::Minute).unwrap()),
            "2026-01-31T11:30:00-03:00"
        );
        assert_eq!(
            to_iso(add(start, -1, DateUnit::Day).unwrap()),
            "2026-01-30T10:00:00-03:00"
        );
        assert_eq!(
            to_iso(add(start, 2, DateUnit::Week).unwrap()),
            "2026-02-14T10:00:00-03:00"
        );
        // The last day of a shorter month, not an overflow into the next.
        assert_eq!(
            to_iso(add(start, 1, DateUnit::Month).unwrap()),
            "2026-02-28T10:00:00-03:00"
        );
        assert_eq!(
            to_iso(add(start, 13, DateUnit::Month).unwrap()),
            "2027-02-28T10:00:00-03:00"
        );
        assert_eq!(
            to_iso(add(start, -2, DateUnit::Month).unwrap()),
            "2025-11-30T10:00:00-03:00"
        );
        assert_eq!(
            to_iso(add(at("2024-02-29"), 1, DateUnit::Year).unwrap()),
            "2025-02-28T00:00:00Z"
        );
        assert_eq!(
            to_iso(add(at("2024-02-29"), 4, DateUnit::Year).unwrap()),
            "2028-02-29T00:00:00Z"
        );
        // Out of the years 1 to 9999 there is no answer, and no overflow.
        assert!(add(start, 9_000, DateUnit::Year).is_none());
        assert!(add(start, -3_000, DateUnit::Year).is_none());
        assert!(add(start, i64::MAX, DateUnit::Week).is_none());
        assert!(add(start, i64::MAX, DateUnit::Month).is_none());
        assert!(add(start, i64::MIN, DateUnit::Year).is_none());
    }

    #[test]
    fn the_time_between_two_dates_is_counted_in_the_unit() {
        let start = at("2026-01-31T10:00:00Z");
        assert_eq!(
            diff(start, at("2026-01-31T10:01:30Z"), DateUnit::Second),
            json!(90)
        );
        assert_eq!(
            diff(start, at("2026-01-31T10:01:30Z"), DateUnit::Minute),
            json!(1.5)
        );
        assert_eq!(
            diff(start, at("2026-02-07T10:00:00Z"), DateUnit::Week),
            json!(1)
        );
        assert_eq!(
            diff(start, at("2026-01-30T10:00:00Z"), DateUnit::Day),
            json!(-1)
        );
        // Offsets do not change an instant.
        assert_eq!(
            diff(start, at("2026-01-31T07:00:00-03:00"), DateUnit::Hour),
            json!(0)
        );
        // Whole calendar months: the last one counts only when complete.
        assert_eq!(
            diff(start, at("2026-02-28T09:59:59Z"), DateUnit::Month),
            json!(0)
        );
        assert_eq!(
            diff(start, at("2026-02-28T10:00:00Z"), DateUnit::Month),
            json!(1)
        );
        assert_eq!(
            diff(start, at("2027-01-31T10:00:00Z"), DateUnit::Month),
            json!(12)
        );
        assert_eq!(
            diff(start, at("2027-01-31T10:00:00Z"), DateUnit::Year),
            json!(1)
        );
        assert_eq!(
            diff(start, at("2027-01-30T10:00:00Z"), DateUnit::Year),
            json!(0)
        );
        assert_eq!(
            diff(start, at("2025-12-31T10:00:00Z"), DateUnit::Month),
            json!(-1)
        );
        assert_eq!(
            diff(start, at("2026-01-01T10:00:00Z"), DateUnit::Month),
            json!(0)
        );
        assert_eq!(
            diff(start, at("2024-01-31T10:00:00Z"), DateUnit::Year),
            json!(-2)
        );
    }

    #[test]
    fn parts_follow_the_calendar_and_the_iso_week() {
        let moment = at("2026-03-01T15:04:05.007-03:00");
        let part = |part| extract(moment, part);
        assert_eq!(part(DatePart::Year), json!(2026));
        assert_eq!(part(DatePart::Quarter), json!(1));
        assert_eq!(part(DatePart::Month), json!(3));
        assert_eq!(part(DatePart::Day), json!(1));
        assert_eq!(part(DatePart::DayOfYear), json!(60));
        assert_eq!(part(DatePart::Weekday), json!(7));
        assert_eq!(part(DatePart::Week), json!(9));
        assert_eq!(part(DatePart::Hour), json!(15));
        assert_eq!(part(DatePart::Minute), json!(4));
        assert_eq!(part(DatePart::Second), json!(5));
        assert_eq!(part(DatePart::Millisecond), json!(7));
        assert_eq!(part(DatePart::Timestamp), json!(1_772_388_245));
        // Known corners of the ISO week calendar.
        for (date, week, weekday) in [
            ("2021-01-03", 53, 7),
            ("2021-01-04", 1, 1),
            ("2020-12-31", 53, 4),
            ("2019-12-30", 1, 1),
            ("2026-12-31", 53, 4),
            ("2027-01-03", 53, 7),
            ("2027-01-04", 1, 1),
            ("2024-12-30", 1, 1),
            ("1970-01-01", 1, 4),
        ] {
            assert_eq!(extract(at(date), DatePart::Week), json!(week), "{date}");
            assert_eq!(
                extract(at(date), DatePart::Weekday),
                json!(weekday),
                "{date}"
            );
        }
        assert_eq!(extract(at("2024-12-31"), DatePart::DayOfYear), json!(366));
        assert_eq!(
            extract(at("1969-12-31T23:59:59Z"), DatePart::Timestamp),
            json!(-1)
        );
    }

    #[test]
    fn rounding_goes_to_the_start_of_a_unit_in_the_moments_own_offset() {
        let moment = at("2026-03-04T15:34:45.500-03:00");
        let to = |unit, rounding| to_iso(round(moment, unit, rounding).unwrap());
        assert_eq!(
            to(DateUnit::Second, Rounding::Down),
            "2026-03-04T15:34:45-03:00"
        );
        assert_eq!(
            to(DateUnit::Second, Rounding::Nearest),
            "2026-03-04T15:34:46-03:00"
        );
        assert_eq!(
            to(DateUnit::Minute, Rounding::Up),
            "2026-03-04T15:35:00-03:00"
        );
        assert_eq!(
            to(DateUnit::Hour, Rounding::Nearest),
            "2026-03-04T16:00:00-03:00"
        );
        assert_eq!(
            to(DateUnit::Day, Rounding::Down),
            "2026-03-04T00:00:00-03:00"
        );
        assert_eq!(to(DateUnit::Day, Rounding::Up), "2026-03-05T00:00:00-03:00");
        // A Wednesday: the week began on Monday the 2nd.
        assert_eq!(
            to(DateUnit::Week, Rounding::Down),
            "2026-03-02T00:00:00-03:00"
        );
        assert_eq!(
            to(DateUnit::Week, Rounding::Up),
            "2026-03-09T00:00:00-03:00"
        );
        assert_eq!(
            to(DateUnit::Month, Rounding::Down),
            "2026-03-01T00:00:00-03:00"
        );
        assert_eq!(
            to(DateUnit::Month, Rounding::Nearest),
            "2026-03-01T00:00:00-03:00"
        );
        assert_eq!(
            to(DateUnit::Year, Rounding::Up),
            "2027-01-01T00:00:00-03:00"
        );
        // What is already at a start stays, whichever way.
        let exact = at("2026-03-01T00:00:00Z");
        assert_eq!(round(exact, DateUnit::Month, Rounding::Up), Some(exact));
        assert!(round(at("9999-12-31T12:00:00Z"), DateUnit::Year, Rounding::Up).is_none());
    }

    #[test]
    fn offsets_are_read_strictly() {
        for (text, minutes) in [
            ("Z", 0),
            ("utc", 0),
            ("+03:00", 180),
            ("-0300", -180),
            ("+05:30", 330),
            ("-12", -720),
            ("+18:00", 1080),
        ] {
            assert_eq!(parse_offset(text), Some(minutes), "{text}");
        }
        for bad in [
            "",
            "3",
            "+3",
            "+03:60",
            "+18:01",
            "+1:00:0",
            "America/Recife",
            "+0a:00",
            "+03:00:00",
        ] {
            assert_eq!(parse_offset(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_moment_is_read_on_and_put_back_on_a_zones_clock() {
        let new_york = crate::schedule_zone::zone("America/New_York").unwrap();
        let shown = |moment: Moment| to_iso(moment);
        assert_eq!(
            shown(at("2027-01-15T12:00:00Z").in_zone(&new_york)),
            "2027-01-15T07:00:00-05:00"
        );
        assert_eq!(
            shown(at("2027-07-15T12:00:00Z").in_zone(&new_york)),
            "2027-07-15T08:00:00-04:00"
        );
        // What a calendar step left in the old offset goes back on the clock.
        for (left, settled) in [
            ("2027-03-14T09:00:00-05:00", "2027-03-14T09:00:00-04:00"),
            ("2027-11-07T09:00:00-04:00", "2027-11-07T09:00:00-05:00"),
            ("2027-06-01T09:00:00-04:00", "2027-06-01T09:00:00-04:00"),
            // Skipped: 02:30 is not shown on 14 March, from either side.
            ("2027-03-14T02:30:00-05:00", "2027-03-14T03:30:00-04:00"),
            ("2027-03-14T02:30:00-04:00", "2027-03-14T03:30:00-04:00"),
            // Shown twice: it stays on the side it came from.
            ("2027-11-07T01:30:00-04:00", "2027-11-07T01:30:00-04:00"),
            ("2027-11-07T01:30:00-05:00", "2027-11-07T01:30:00-05:00"),
        ] {
            assert_eq!(shown(at(left).on_clock_of(&new_york)), settled, "{left}");
        }
        // A fixed offset is a clock that never changes.
        let fixed = crate::schedule_zone::zone("-03:00").unwrap();
        let moment = at("2027-03-14T02:30:00-03:00");
        assert_eq!(moment.on_clock_of(&fixed), moment);
        assert_eq!(
            shown(at("2027-03-14T12:00:00Z").in_zone(&fixed)),
            "2027-03-14T09:00:00-03:00"
        );
    }

    #[test]
    fn a_step_in_a_zone_keeps_the_time_of_day_on_its_clock() {
        let zone = crate::schedule_zone::zone("America/New_York").unwrap();
        let before = parse_text("2026-03-07T15:00:00Z").unwrap();
        let iso = |amount, unit| to_iso(add_in(before, amount, unit, &zone).unwrap());
        assert_eq!(iso(1, DateUnit::Day), "2026-03-08T10:00:00-04:00");
        assert_eq!(iso(24, DateUnit::Hour), "2026-03-08T11:00:00-04:00");
        assert_eq!(iso(1, DateUnit::Month), "2026-04-07T10:00:00-04:00");
        assert_eq!(iso(0, DateUnit::Day), "2026-03-07T10:00:00-05:00");
        assert!(add_in(before, i64::MAX, DateUnit::Day, &zone).is_none());
    }
}
