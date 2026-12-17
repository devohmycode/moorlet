//! Readers for the AI services other than Claude Code and Codex: each reads its own sign-in, as
//! the service's own tool stored it on this PC, and asks the service how much of its limits is
//! used. Ported from Trayglow (Taskbar-Hub), which reads the same services the same way.
//!
//! Rules every reader keeps:
//! - a sign-in is only read; no tool's file, credential or database is ever written;
//! - a token that needs renewing is renewed in memory only, when the service's own tool does it
//!   the same way and Trayglow does too; the new token is never stored;
//! - nothing but the service's own address receives a token;
//! - a token or other secret never goes into a message, a log or an error.

use crate::ai::Window;

pub mod amp;
pub mod antigravity;
pub mod copilot;
pub mod cursor;
pub mod droid;
pub mod grok;
pub mod opencode;
pub mod warp;

/// What a reader found.
pub enum Poll {
    /// The limit windows, the shortest first (labels in French: "Session", "Semaine", "Mois"…).
    Read(Vec<Window>),
    /// The service is not signed in on this PC (no sign-in found): nothing to show.
    Absent,
    /// The service could not be read: why (in French, without any secret), and how many seconds
    /// it asks to wait before the next try, when it says.
    Failed(String, Option<u64>),
}

/// Reads the service with key `key` (one of `crate::ai::OTHERS`).
pub fn poll(key: &str) -> Poll {
    match key {
        "antigravity" => antigravity::poll(false),
        "antigravity_claude" => antigravity::poll(true),
        "opencode" => opencode::poll(),
        "cursor" => cursor::poll(),
        "grok" => grok::poll(),
        "droid" => droid::poll(),
        "copilot" => copilot::poll(),
        "amp" => amp::poll(),
        "warp" => warp::poll(),
        _ => Poll::Absent,
    }
}

/// How often each service is asked, in milliseconds.
pub const EVERY: u64 = 5 * 60 * 1000;

/// The user's home folder.
pub fn home() -> std::path::PathBuf {
    std::env::var("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default()
}

/// A JSON file, or None when it is missing or not JSON.
pub fn read_json(path: &std::path::Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// A time such as "2026-12-16T15:04:05Z" or "2026-12-16T15:04:05.123+01:00", as Unix milliseconds.
pub fn parse_iso8601(text: &str) -> Option<u64> {
    let text = text.trim();
    let (date, rest) = text.split_once(['T', ' '])?;
    let mut d = date.split('-');
    let (year, month, day): (i64, i64, i64) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    // The time, then an optional fraction, then Z or an offset.
    let zone_at = rest.find(['Z', 'z', '+']).or_else(|| rest.rfind('-').filter(|&i| i >= 8)).unwrap_or(rest.len());
    let (clock, zone) = rest.split_at(zone_at);
    let clock = clock.split('.').next()?;
    let mut c = clock.split(':');
    let (hour, minute): (i64, i64) = (c.next()?.parse().ok()?, c.next()?.parse().ok()?);
    let second: i64 = c.next().map(|s| s.parse().ok()).unwrap_or(Some(0))?;
    let offset = match zone.chars().next() {
        Some('+') | Some('-') => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let digits: String = zone[1..].chars().filter(|c| c.is_ascii_digit()).collect();
            let (h, m): (i64, i64) = (digits.get(..2)?.parse().ok()?, digits.get(2..4).unwrap_or("0").parse().ok()?);
            sign * (h * 3600 + m * 60)
        }
        _ => 0,
    };
    // Days since 1970 (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    (seconds >= 0).then_some(seconds as u64 * 1000)
}

/// A window from a share used (0 to 100) and an optional reset time (Unix milliseconds).
pub fn window(label: &str, percent: f64, resets_at: Option<u64>) -> Window {
    Window { label: label.to_string(), percent: percent.clamp(0.0, 100.0), resets_at }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_iso_times() {
        assert_eq!(parse_iso8601("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso8601("2026-12-16T15:04:05Z"), Some(1_797_433_445_000));
        assert_eq!(parse_iso8601("2026-12-16T16:04:05.250+01:00"), Some(1_797_433_445_000));
        assert_eq!(parse_iso8601("2026-12-16T10:04:05-05:00"), Some(1_797_433_445_000));
    }
}
