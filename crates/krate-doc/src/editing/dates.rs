//! The values of date and time fields as numbers, and back.
//!
//! A date, a week and a local time are milliseconds since 1970, a month is months since
//! then, a time is milliseconds since midnight.

const DAY: i64 = 86_400_000;

/// Days since 1970 of a date of the Gregorian calendar.
pub(crate) fn days(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let of_era = y - era * 400;
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// Year, month and day.
pub(crate) fn date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z - era * 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    (year + era * 400 + i64::from(month <= 2), month, of_year - (153 * m + 2) / 5 + 1)
}

pub fn month_days(year: i64, month: i64) -> i64 {
    let next = if month == 12 { days(year + 1, 1, 1) } else { days(year, month + 1, 1) };
    next - days(year, month, 1)
}

fn digits(text: &str, least: usize) -> Option<i64> {
    (text.len() >= least && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok()).flatten()
}

fn parse_month(text: &str) -> Option<(i64, i64)> {
    let (year, month) = text.rsplit_once('-')?;
    let (year, month) = (digits(year, 4)?, digits(month, 2).filter(|_| month.len() == 2)?);
    (year > 0 && year <= 275_760 && (1..=12).contains(&month)).then_some((year, month))
}

fn parse_date(text: &str) -> Option<i64> {
    let (head, day) = text.rsplit_once('-')?;
    let (year, month) = parse_month(head)?;
    let day = digits(day, 2).filter(|_| day.len() == 2)?;
    (1..=month_days(year, month)).contains(&day).then(|| days(year, month, day))
}

fn parse_time(text: &str) -> Option<i64> {
    let mut parts = text.split(':');
    let two = |t: Option<&str>, most: i64| digits(t?, 2).filter(|v| *v <= most && t.is_some_and(|t| t.len() == 2));
    let hour = two(parts.next(), 23)?;
    let minute = two(parts.next(), 59)?;
    let mut ms = 0;
    if let Some(second) = parts.next() {
        let (whole, part) = second.split_once('.').map_or((second, None), |(a, b)| (a, Some(b)));
        ms = two(Some(whole), 59)? * 1000;
        if let Some(part) = part {
            digits(part, 1).filter(|_| part.len() <= 3)?;
            ms += format!("{part:0<3}").parse::<i64>().ok()?;
        }
    }
    parts.next().is_none().then_some((hour * 60 + minute) * 60_000 + ms)
}

/// The Monday of the first week of a year, in days since 1970.
fn first_week(year: i64) -> i64 {
    let fourth = days(year, 1, 4);
    fourth - (fourth + 3).rem_euclid(7)
}

/// The number of a value, when it is one.
pub fn number(kind: &str, text: &str) -> Option<f64> {
    let ms = match kind {
        "date" => parse_date(text)? * DAY,
        "month" => {
            let (year, month) = parse_month(text)?;
            (year - 1970) * 12 + month - 1
        }
        "week" => {
            let (year, week) = text.split_once("-W")?;
            let (year, number) = (digits(year, 4)?, digits(week, 2).filter(|_| week.len() == 2)?);
            let monday = first_week(year) + (number - 1) * 7;
            (year > 0 && number > 0 && monday < first_week(year + 1)).then_some(monday * DAY)?
        }
        "time" => parse_time(text)?,
        "datetime-local" => {
            let (date, time) = text.split_once(['T', ' '])?;
            parse_date(date)? * DAY + parse_time(time)?
        }
        _ => return None,
    };
    Some(ms as f64)
}

fn time_text(ms: i64) -> String {
    let (hour, minute, second, part) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    let mut out = format!("{hour:02}:{minute:02}");
    if second != 0 || part != 0 {
        out += &format!(":{second:02}");
    }
    if part != 0 {
        out += format!(".{part:03}").trim_end_matches('0');
    }
    out
}

/// The value of a number; empty when there is none.
pub fn text(kind: &str, number: f64) -> String {
    if !number.is_finite() {
        return String::new();
    }
    let n = number.round() as i64;
    let day = |n: i64| {
        let (y, m, d) = date(n.div_euclid(DAY));
        format!("{y:04}-{m:02}-{d:02}")
    };
    match kind {
        "date" => day(n),
        "month" => format!("{:04}-{:02}", 1970 + n.div_euclid(12), n.rem_euclid(12) + 1),
        "week" => {
            let today = n.div_euclid(DAY);
            let (mut year, ..) = date(today);
            if today >= first_week(year + 1) {
                year += 1;
            } else if today < first_week(year) {
                year -= 1;
            }
            format!("{year:04}-W{:02}", (today - first_week(year)) / 7 + 1)
        }
        "time" => time_text(n.rem_euclid(DAY)),
        "datetime-local" => format!("{}T{}", day(n), time_text(n.rem_euclid(DAY))),
        _ => String::new(),
    }
}

/// What a step of one is, and how many the attribute has without a value.
pub fn step(kind: &str) -> (f64, f64) {
    match kind {
        "date" => (DAY as f64, 1.0),
        "week" => (7.0 * DAY as f64, 1.0),
        "month" => (1.0, 1.0),
        _ => (1000.0, 60.0),
    }
}

pub fn is_date(kind: &str) -> bool {
    matches!(kind, "date" | "month" | "week" | "time" | "datetime-local")
}
