//! Local dates and times for the notes, the reminders and the local calendar: conversions between
//! Unix milliseconds and the PC's local time (its time zone and summer time), and the short French
//! phrases one types to say when (« demain 9:00 », « 18/12 14:30-15:30 », « dans 10 min »).

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime};

/// A local date and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Local {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

const EPOCH_TICKS: u64 = 116_444_736_000_000_000;

/// Unix milliseconds now.
pub fn now_ms() -> u64 {
    crate::ai::now_ms()
}

/// `ms` in local time.
pub fn local(ms: u64) -> Local {
    let ticks = ms * 10_000 + EPOCH_TICKS;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file, &mut utc);
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            local = utc;
        }
    }
    Local { year: local.wYear as i32, month: local.wMonth as u32, day: local.wDay as u32, hour: local.wHour as u32, minute: local.wMinute as u32 }
}

/// Unix milliseconds of local time `t`.
pub fn to_ms(t: Local) -> u64 {
    let local = SYSTEMTIME { wYear: t.year as u16, wMonth: t.month as u16, wDay: t.day as u16, wHour: t.hour as u16, wMinute: t.minute as u16, ..Default::default() };
    let (mut utc, mut file) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        if TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).is_err() {
            utc = local;
        }
        let _ = SystemTimeToFileTime(&utc, &mut file);
    }
    let ticks = (file.dwHighDateTime as u64) << 32 | file.dwLowDateTime as u64;
    ticks.saturating_sub(EPOCH_TICKS) / 10_000
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

/// A date as « 2026-12-18 ».
pub fn iso(y: i32, m: u32, d: u32) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}

/// The date `n` days after `iso` (« 2026-12-18 »).
pub fn add_days(iso_date: &str, n: i64) -> String {
    let (y, m, d) = parse_iso(iso_date).unwrap_or((1970, 1, 1));
    let (y, m, d) = civil_from_days(days_from_civil(y, m, d) + n);
    iso(y, m, d)
}

pub fn parse_iso(s: &str) -> Option<(i32, u32, u32)> {
    let mut parts = s.split('-');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// Today's local date, as « 2026-12-18 ».
pub fn today() -> String {
    let t = local(now_ms());
    iso(t.year, t.month, t.day)
}

/// Day 0 is Monday.
pub fn weekday(y: i32, m: u32, d: u32) -> u32 {
    // 1970-01-01 was a Thursday (3).
    ((days_from_civil(y, m, d) + 3).rem_euclid(7)) as u32
}

const DAYS: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];
const MONTHS: [&str; 12] = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];

/// « jeudi 18 décembre ».
pub fn long_date(iso_date: &str) -> String {
    let Some((y, m, d)) = parse_iso(iso_date) else { return iso_date.to_string() };
    format!("{} {d} {}", DAYS[weekday(y, m, d) as usize], MONTHS[(m - 1) as usize % 12])
}

/// « 18/12 14:30 », or « 14:30 » today.
pub fn short(ms: u64) -> String {
    let t = local(ms);
    let now = local(now_ms());
    if (t.year, t.month, t.day) == (now.year, now.month, now.day) {
        format!("{}:{:02}", t.hour, t.minute)
    } else {
        format!("{:02}/{:02} {}:{:02}", t.day, t.month, t.hour, t.minute)
    }
}

/// When a phrase says: its start, its end when it gives one, whether it is a whole day, and the
/// rest of the text (the title).
#[derive(Debug, PartialEq)]
pub struct When {
    pub start: u64,
    pub end: Option<u64>,
    pub all_day: bool,
    pub rest: String,
}

fn time_of(word: &str) -> Option<(u32, u32)> {
    let w = word.to_lowercase();
    let (h, m) = match w.split_once([':', 'h']) {
        Some((h, m)) => (h.parse().ok()?, if m.is_empty() { 0 } else { m.parse().ok()? }),
        None => return None,
    };
    (h < 24 && m < 60).then_some((h, m))
}

fn date_of(word: &str, today: (i32, u32, u32)) -> Option<(i32, u32, u32)> {
    let parts: Vec<&str> = word.split('/').collect();
    let (d, m): (u32, u32) = match parts.as_slice() {
        [d, m] | [d, m, _] => (d.parse().ok()?, m.parse().ok()?),
        _ => return None,
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = match parts.get(2) {
        Some(y) => {
            let y: i32 = y.parse().ok()?;
            if y < 100 { 2000 + y } else { y }
        }
        // Without a year: this year, or next year for a date already past.
        None if (m, d) < (today.1, today.2) => today.0 + 1,
        None => today.0,
    };
    Some((y, m, d))
}

/// Reads when `text` starts with, as of `now` (Unix ms): « dans 10 min », « dans 2 h »,
/// « demain », « aujourd'hui », a day of the week, « 18/12 » or « 18/12/2026 », each optionally
/// followed by « 14:30 » or « 14:30-15:30 »; or a time alone (today, or tomorrow once past when
/// `future`). A date without a time is a whole day.
pub fn parse(text: &str, now: u64, future: bool) -> Option<When> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let t = local(now);
    let today = (t.year, t.month, t.day);
    let rest = |n: usize| words[n.min(words.len())..].join(" ");

    if lower.first().map(String::as_str) == Some("dans") && words.len() >= 3 {
        let n: u64 = lower[1].parse().ok()?;
        let unit = lower[2].as_str();
        let minutes = if unit.starts_with("min") {
            n
        } else if unit.starts_with('h') {
            n * 60
        } else if unit.starts_with('j') {
            n * 24 * 60
        } else {
            return None;
        };
        return Some(When { start: now + minutes * 60_000, end: None, all_day: false, rest: rest(3) });
    }

    let mut used = 0;
    let day = match lower.first().map(String::as_str) {
        Some("demain") => {
            used = 1;
            Some(civil_from_days(days_from_civil(today.0, today.1, today.2) + 1))
        }
        Some("aujourd'hui" | "aujourd’hui") => {
            used = 1;
            Some(today)
        }
        Some(w) if DAYS.contains(&w) => {
            used = 1;
            let target = DAYS.iter().position(|d| *d == w).unwrap() as i64;
            let current = weekday(today.0, today.1, today.2) as i64;
            let ahead = (target - current).rem_euclid(7);
            let ahead = if ahead == 0 { 7 } else { ahead };
            Some(civil_from_days(days_from_civil(today.0, today.1, today.2) + ahead))
        }
        Some(w) => date_of(w, today).inspect(|_| used = 1),
        None => None,
    };

    // A time, or a span « 14:30-15:30 ».
    let span = lower.get(used).and_then(|w| {
        let (a, b) = w.split_once('-').map_or((w.as_str(), None), |(a, b)| (a, Some(b)));
        let start = time_of(a)?;
        let end = match b {
            Some(b) => Some(time_of(b)?),
            None => None,
        };
        Some((start, end))
    });
    if span.is_some() {
        used += 1;
    }

    let at = |(y, m, d): (i32, u32, u32), (h, mi): (u32, u32)| to_ms(Local { year: y, month: m, day: d, hour: h, minute: mi });
    match (day, span) {
        (Some(day), Some((start, end))) => Some(When { start: at(day, start), end: end.map(|e| at(day, e)), all_day: false, rest: rest(used) }),
        (Some(day), None) => Some(When { start: at(day, (0, 0)), end: Some(at(civil_from_days(days_from_civil(day.0, day.1, day.2) + 1), (0, 0))), all_day: true, rest: rest(used) }),
        (None, Some((start, end))) => {
            let mut day = today;
            if future && at(day, start) <= now {
                day = civil_from_days(days_from_civil(today.0, today.1, today.2) + 1);
            }
            Some(When { start: at(day, start), end: end.map(|e| at(day, e)), all_day: false, rest: rest(used) })
        }
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_days_round_trip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(days_from_civil(2026, 12, 18)), (2026, 12, 18));
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29) + 1), (2024, 3, 1));
        assert_eq!(add_days("2026-12-31", 1), "2027-01-01");
        // 2026-12-18 is a Friday.
        assert_eq!(weekday(2026, 12, 18), 4);
    }

    #[test]
    fn phrases_say_when() {
        let now = to_ms(Local { year: 2026, month: 12, day: 18, hour: 10, minute: 0 });
        let w = parse("dans 10 min Pause", now, true).unwrap();
        assert_eq!((w.start - now, w.rest.as_str()), (600_000, "Pause"));
        let w = parse("18:30 Appeler Paul", now, true).unwrap();
        assert_eq!(local(w.start), Local { year: 2026, month: 12, day: 18, hour: 18, minute: 30 });
        assert_eq!(w.rest, "Appeler Paul");
        // Past today: tomorrow.
        let w = parse("9h Réunion", now, true).unwrap();
        assert_eq!(local(w.start).day, 19);
        let w = parse("demain 14:30-15:30 Dentiste", now, false).unwrap();
        assert_eq!(local(w.start).hour, 14);
        assert_eq!(local(w.end.unwrap()).hour, 15);
        assert_eq!(w.rest, "Dentiste");
        let w = parse("24/12 Réveillon", now, false).unwrap();
        assert!(w.all_day);
        assert_eq!(local(w.start).day, 24);
        // A date past this year: next year.
        assert_eq!(local(parse("02/01 Soldes", now, false).unwrap().start).year, 2027);
        assert_eq!(local(parse("lundi 9:00 Point", now, false).unwrap().start).day, 21);
        assert!(parse("Sans date", now, true).is_none());
    }
}
