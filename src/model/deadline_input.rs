use super::Deadline;
use chrono::{
    Datelike, Days, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike, Weekday,
};

impl Deadline {
    pub fn parse(raw: &str, now: NaiveDateTime) -> Result<Option<Self>, &'static str> {
        let text = raw.to_ascii_lowercase();
        let words: Vec<_> = text.split_whitespace().collect();
        if words.is_empty() {
            return Ok(None);
        }
        resolve(&words, now)
            // Saved deadlines must round-trip through the four-digit date field.
            .filter(|due| (1..=9999).contains(&due.date().year()))
            .map(Some)
            .ok_or("Try “tomorrow at noon”, YYYY-MM-DD or HH:MM.")
    }
}

fn resolve(words: &[&str], now: NaiveDateTime) -> Option<Deadline> {
    let today = now.date();
    // Only a clock without a day rolls forward when the time has passed.
    if let Some(time) = clock(words.strip_prefix(&["at"]).unwrap_or(words)) {
        let day = if time > now.time() {
            today
        } else {
            today.succ_opt()?
        };
        return Some(Deadline::At(day.and_time(time)));
    }

    let (day, rest) = match words {
        ["today", rest @ ..] => (today, rest),
        ["tomorrow", rest @ ..] => (today.succ_opt()?, rest),
        ["day", "after", "tomorrow", rest @ ..] => (today.checked_add_days(Days::new(2))?, rest),
        ["next", "week", rest @ ..] => (today.checked_add_days(Days::new(7))?, rest),
        ["next", "month", rest @ ..] => (today.checked_add_months(Months::new(1))?, rest),
        ["next", "year", rest @ ..] => (today.checked_add_months(Months::new(12))?, rest),
        ["next", name, rest @ ..] => (next_weekday(today, name.parse().ok()?)?, rest),
        ["in", amount, tail @ ..] => {
            let (count, unit, rest) = interval(amount, tail)?;
            let add_months = |n: u64| today.checked_add_months(Months::new(n.try_into().ok()?));
            let day = match unit {
                "m" | "min" | "mins" | "minute" | "minutes" if rest.is_empty() => {
                    return after_minutes(now, count);
                }
                "h" | "hr" | "hrs" | "hour" | "hours" if rest.is_empty() => {
                    return after_minutes(now, count.checked_mul(60)?);
                }
                "d" | "day" | "days" => today.checked_add_days(Days::new(count))?,
                "w" | "week" | "weeks" => {
                    today.checked_add_days(Days::new(count.checked_mul(7)?))?
                }
                "mo" | "month" | "months" => add_months(count)?,
                "y" | "year" | "years" => add_months(count.checked_mul(12)?)?,
                _ => return None,
            };
            (day, rest)
        }
        [word, rest @ ..] => {
            if let Ok(weekday) = word.parse() {
                (next_weekday(today, weekday)?, rest)
            } else if let Ok(date) = NaiveDate::parse_from_str(word, "%Y-%m-%d") {
                (date.to_string() == *word).then_some((date, rest))?
            } else {
                calendar_boundary(today, words)?
            }
        }
        [] => return None,
    };
    if rest.is_empty() {
        return Some(Deadline::Day(day));
    }
    let time = clock(rest.strip_prefix(&["at"]).unwrap_or(rest))?;
    Some(Deadline::At(day.and_time(time)))
}

fn calendar_boundary<'a>(
    today: NaiveDate,
    words: &'a [&'a str],
) -> Option<(NaiveDate, &'a [&'a str])> {
    let words = match words {
        ["at", "the", rest @ ..] | ["the", rest @ ..] => rest,
        _ => words,
    };
    let (end, period) = match words {
        ["beginning" | "start", "of", rest @ ..] | ["first", "day", "of", rest @ ..] => {
            (false, rest)
        }
        ["end", "of", rest @ ..] | ["last", "day", "of", rest @ ..] => (true, rest),
        _ => return None,
    };
    let (next, unit, rest) = match period {
        ["next", unit, rest @ ..] | ["the", "next", unit, rest @ ..] => (true, unit, rest),
        ["this" | "the", unit, rest @ ..] | [unit, rest @ ..] => (false, unit, rest),
        [] => return None,
    };

    // Count from the first day so shorter months and leap years work the same way.
    // The last day of a period is the day before the following period starts.
    let offset = u32::from(next) + u32::from(end);
    let start = match *unit {
        "week" => today
            .week(Weekday::Mon)
            .first_day()
            .checked_add_days(Days::new(7 * u64::from(offset)))?,
        "month" => today.with_day(1)?.checked_add_months(Months::new(offset))?,
        "year" => today
            .with_ordinal(1)?
            .checked_add_months(Months::new(12 * offset))?,
        _ => return None,
    };
    Some((if end { start.pred_opt()? } else { start }, rest))
}

fn next_weekday(today: NaiveDate, target: Weekday) -> Option<NaiveDate> {
    let days = target.days_since(today.weekday());
    today.checked_add_days(Days::new(if days == 0 { 7 } else { days.into() }))
}

// Accept both "in 2 hours" and "in 2h". Leave any following clock for the caller.
fn interval<'a>(amount: &'a str, tail: &'a [&'a str]) -> Option<(u64, &'a str, &'a [&'a str])> {
    let digits = amount.bytes().take_while(u8::is_ascii_digit).count();
    let (number, suffix) = amount.split_at(digits);
    let count = match amount {
        "a" | "an" | "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        _ => number.parse().ok()?,
    };
    if count == 0 {
        return None;
    }
    if digits > 0 && !suffix.is_empty() {
        return Some((count, suffix, tail));
    }
    let (unit, rest) = tail.split_first()?;
    Some((count, unit, rest))
}

fn after_minutes(now: NaiveDateTime, minutes: u64) -> Option<Deadline> {
    let start = now.date().and_hms_opt(now.hour(), now.minute(), 0)?;
    let delta = TimeDelta::try_minutes(minutes.try_into().ok()?)?;
    Some(Deadline::At(start.checked_add_signed(delta)?))
}

fn clock(words: &[&str]) -> Option<NaiveTime> {
    let (value, period) = match words {
        ["noon"] => return NaiveTime::from_hms_opt(12, 0, 0),
        ["midnight"] => return NaiveTime::from_hms_opt(0, 0, 0),
        [value, period @ ("am" | "pm")] => (*value, Some(*period)),
        [word] if word.ends_with("am") || word.ends_with("pm") => {
            let (value, period) = word.split_at(word.len() - 2);
            (value, Some(period))
        }
        [word] => (*word, None),
        _ => return None,
    };
    let (hour, minute) = match value.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h, m),
        None if period.is_some() => (value, "00"),
        _ => return None,
    };
    if hour.len() > 2
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mut hour: u32 = hour.parse().ok()?;
    if let Some(period) = period {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + if period == "pm" { 12 } else { 0 };
    }
    NaiveTime::from_hms_opt(hour, minute.parse().ok()?, 0)
}
