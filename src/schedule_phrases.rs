use crate::model::{Error, Result};
use std::borrow::Cow;

/// Translate the bounded aliases into the existing interval, one-shot and cron forms.
pub(crate) fn canonical(expression: &str) -> Cow<'_, str> {
    let bytes = expression.as_bytes();
    if bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
        && matches!(bytes.get(10), Some(b't' | b'T' | b' '))
    {
        return Cow::Owned(format!("at:{expression}"));
    }
    if bytes.first().is_some_and(u8::is_ascii_digit) {
        return duration_alias(expression)
            .map(|duration| Cow::Owned(format!("@every {duration}")))
            .unwrap_or(Cow::Borrowed(expression));
    }
    if !bytes.first().is_some_and(u8::is_ascii_alphabetic)
        || expression.starts_with("at:")
        || expression.starts_with("in:")
        || expression.starts_with("interval:")
        || expression.starts_with("TZ=")
        || expression.starts_with("CRON_TZ=")
    {
        return Cow::Borrowed(expression);
    }
    let lower = expression.to_ascii_lowercase();
    if let Some(delay) = lower.strip_prefix("in ") {
        let delay = delay.trim();
        let normalized = duration_alias(delay).unwrap_or(Cow::Borrowed(delay));
        return Cow::Owned(format!("in:{normalized}"));
    }
    let phrase = lower.strip_prefix("every ").unwrap_or(&lower).trim();
    if let Some(duration) = duration_alias(phrase) {
        return Cow::Owned(format!("@every {duration}"));
    }
    clock_phrase(phrase)
        .map(Cow::Owned)
        .unwrap_or(Cow::Borrowed(expression))
}

fn duration_alias(phrase: &str) -> Option<Cow<'_, str>> {
    if starts_duration(phrase) {
        return Some(Cow::Borrowed(phrase));
    }
    let amount_end = phrase.bytes().take_while(u8::is_ascii_digit).count();
    let (amount, unit) = phrase.split_at(amount_end);
    let unit = match unit.trim().to_ascii_lowercase().as_str() {
        "m" | "min" | "mins" | "minute" | "minutes" => 'm',
        "h" | "hr" | "hrs" | "hour" | "hours" => 'h',
        "d" | "day" | "days" => 'd',
        _ => return None,
    };
    let amount = if amount.is_empty() { "1" } else { amount };
    Some(Cow::Owned(format!("{amount}{unit}")))
}

fn starts_duration(phrase: &str) -> bool {
    phrase
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_digit())
        && phrase
            .bytes()
            .any(|byte| matches!(byte, b's' | b'm' | b'h' | b'd'))
        && phrase.bytes().all(|byte| {
            byte.is_ascii_digit()
                || byte.is_ascii_whitespace()
                || matches!(byte, b's' | b'm' | b'h' | b'd')
        })
}

fn clock_phrase(phrase: &str) -> Option<String> {
    let (phrase, meridian) = if let Some(clock) = phrase.strip_suffix("am") {
        (clock.trim_end(), Some(false))
    } else if let Some(clock) = phrase.strip_suffix("pm") {
        (clock.trim_end(), Some(true))
    } else {
        (phrase, None)
    };
    let (when, clock) = phrase.rsplit_once(char::is_whitespace)?;
    let (hour, minute) = match clock.split_once(':') {
        Some((hour, minute)) if minute.len() == 2 => (hour, minute),
        None => (clock, "00"),
        _ => return None,
    };
    if !(1..=2).contains(&hour.len())
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let hour: u8 = hour.parse().ok()?;
    let minute: u8 = minute.parse().ok()?;
    let hour = match meridian {
        Some(pm) if (1..=12).contains(&hour) => hour % 12 + if pm { 12 } else { 0 },
        None if hour < 24 => hour,
        _ => return None,
    };
    if minute >= 60 {
        return None;
    }
    let when = when.trim_end();
    let when = match when.rsplit_once(char::is_whitespace) {
        Some((days, "at")) => days.trim(),
        _ => when,
    };
    let weekdays = match when {
        "day" | "daily" | "everyday" => "*".into(),
        "weekday" | "weekdays" => "1-5".into(),
        "weekend" | "weekends" => "0,6".into(),
        days => days
            .replace(", and ", ",")
            .replace(" and ", ",")
            .split(',')
            .map(|day| {
                Some(match day.trim() {
                    "sun" | "sunday" => "0",
                    "mon" | "monday" => "1",
                    "tue" | "tuesday" => "2",
                    "wed" | "wednesday" => "3",
                    "thu" | "thursday" => "4",
                    "fri" | "friday" => "5",
                    "sat" | "saturday" => "6",
                    _ => return None,
                })
            })
            .collect::<Option<Vec<_>>>()?
            .join(","),
    };
    Some(format!("{minute} {hour} * * {weekdays}"))
}

/// Read one or more descending units. Each unit can occur once.
pub(crate) fn parse_interval(mut value: &str) -> Result<i64> {
    const MAX_INTERVAL_MS: i64 = 31_536_000_000;
    let invalid =
        || Error::Invalid("use a duration such as 15m or 1h30m in descending units".into());
    let out_of_range = || Error::Invalid("interval must be between 1 second and 365 days".into());
    let mut previous = i64::MAX;
    let mut total = 0_i64;
    while !value.is_empty() {
        let unit = value
            .bytes()
            .position(|byte| !byte.is_ascii_digit())
            .ok_or_else(invalid)?;
        let amount: i64 = value[..unit]
            .parse()
            .ok()
            .filter(|amount| *amount > 0)
            .ok_or_else(invalid)?;
        let scale = match value.as_bytes()[unit] {
            b's' => 1_000,
            b'm' => 60_000,
            b'h' => 3_600_000,
            b'd' => 86_400_000,
            _ => return Err(invalid()),
        };
        if scale >= previous {
            return Err(invalid());
        }
        total = amount
            .checked_mul(scale)
            .and_then(|part| total.checked_add(part))
            .filter(|millis| *millis <= MAX_INTERVAL_MS)
            .ok_or_else(out_of_range)?;
        previous = scale;
        value = value[unit + 1..].trim_start_matches(|ch: char| ch.is_ascii_whitespace());
    }
    (total > 0).then_some(total).ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use crate::datetime::parse_text;
    use crate::workflow_nodes::{
        ScheduleSpec, next_fire_ms, parse_schedule, same_one_shot_schedule,
    };

    #[test]
    fn wall_clock_aliases_match_explicit_cron_across_clock_changes() {
        let zone = "TZ=America/New_York ";
        for (phrase, cron) in [
            ("every Monday, Wednesday at 9:30am", "30 9 * * 1,3"),
            (
                "every Monday, Wednesday, and Friday at 9:30am",
                "30 9 * * 1,3,5",
            ),
            ("weekday at 5 pm", "0 17 * * 1-5"),
            ("weekdays at 9", "0 9 * * 1-5"),
            ("every day at 12am", "0 0 * * *"),
            ("everyday at 18:15", "15 18 * * *"),
            ("Sunday 12pm", "0 12 * * 0"),
        ] {
            assert_eq!(
                parse_schedule(&format!("{zone}{phrase}")).unwrap(),
                parse_schedule(&format!("{zone}{cron}")).unwrap(),
                "{phrase}"
            );
        }
        for (start, expected) in [
            ("2026-03-07T14:00:01Z", "2026-03-08T13:00:00Z"),
            ("2026-10-31T13:00:01Z", "2026-11-01T14:00:00Z"),
        ] {
            let start = parse_text(start).unwrap().millis;
            let expected = parse_text(expected).unwrap().millis;
            let phrase = next_fire_ms(&format!("{zone}weekends at 9am"), start).unwrap();
            let cron = next_fire_ms(&format!("{zone}0 9 * * 0,6"), start).unwrap();
            assert_eq!(phrase, expected);
            assert_eq!(cron, expected);
        }
    }

    #[test]
    fn only_unambiguous_aliases_apply_and_one_shot_identities_are_stable() {
        assert_eq!(
            parse_schedule("1h30m").unwrap(),
            ScheduleSpec::IntervalMs(5_400_000)
        );
        assert_eq!(
            parse_schedule("every 1h 30m").unwrap(),
            ScheduleSpec::IntervalMs(5_400_000)
        );
        assert_eq!(
            parse_schedule("in 1h30m").unwrap(),
            ScheduleSpec::After(5_400_000)
        );
        assert_eq!(
            parse_schedule("in 90 minutes").unwrap(),
            ScheduleSpec::After(5_400_000)
        );
        assert_eq!(
            parse_schedule("every hour").unwrap(),
            ScheduleSpec::IntervalMs(3_600_000)
        );
        assert_eq!(
            parse_schedule("2 days").unwrap(),
            ScheduleSpec::IntervalMs(172_800_000)
        );
        assert!(same_one_shot_schedule(Some("in:90m"), "in 1h30m"));
        assert!(!same_one_shot_schedule(Some("every 90m"), "in 1h30m"));
        assert!(same_one_shot_schedule(
            Some("at:2027-01-05T09:00Z"),
            "2027-01-05T11:00+02:00"
        ));
        assert!(parse_schedule("0 0 1 1 0").is_ok());
        for invalid in [
            "every Monday morning",
            "every day at 9-ish",
            "weekdays at 13am",
            "daily at 12:60",
            "every 1m2h",
            "every 1h2h",
            "in 365d1s",
            "in 1.5h",
            "in 30m jitter:2s",
            "2027-01-05T09:00Z jitter:2s",
            "TZ=UTC every 30m",
            "TZ=UTC in 1h30m",
        ] {
            assert!(parse_schedule(invalid).is_err(), "{invalid}");
        }
    }
}
