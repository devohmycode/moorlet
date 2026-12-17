//! Amp: the balance text `amp usage` prints, read from the CLI, or from the RPC it calls when the
//! user set an access token in `AMP_API_KEY`.
//!
//! The CLI's own session lives five minutes and the CLI renews it by rotating its refresh token,
//! so only the CLI may use it: Moorlet runs `amp usage` and never reads `secrets.json` itself.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{Poll, home, parse_iso8601, window};
use crate::ai::now_ms;

const HOST: &str = "ampcode.com";
/// The internal RPC `amp usage` calls; it answers with the text the CLI prints.
const PATH: &str = "/api/internal?userDisplayBalanceInfo";
const CLI_TIMEOUT: Duration = Duration::from_secs(30);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

pub fn poll() -> Poll {
    let text = match environment("AMP_API_KEY").and_then(|t| valid_token(&t)) {
        Some(token) => fetch(&token),
        None => match cli() {
            Some(cli) => cli_usage(&cli),
            None => return Poll::Absent,
        },
    };
    match text {
        Ok(text) => match windows(&text, now_ms(), remember_free_grant) {
            Some(found) => Poll::Read(found),
            None => Poll::Failed("pas de limite à mesurer".into(), None),
        },
        Err(poll) => poll,
    }
}

/// The daily Amp Free grant, which Amp does not report: the largest balance left seen since
/// Moorlet started, since the balance is full at the start of each day. Kept in memory only.
fn remember_free_grant(remaining: f64) -> f64 {
    static GRANT: Mutex<f64> = Mutex::new(0.0);
    let mut grant = GRANT.lock().unwrap_or_else(|e| e.into_inner());
    *grant = grant.max(remaining);
    *grant
}

/// Where the CLI keeps its sign-in; only checked for being there.
fn secrets_file() -> PathBuf {
    let data = environment("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local").join("share"));
    data.join("amp").join("secrets.json")
}

/// The native install in `~\.amp\bin`, otherwise the first `amp` on `PATH` (an npm install is an
/// `amp.cmd` shim).
fn cli() -> Option<PathBuf> {
    let native = home().join(".amp").join("bin").join("amp.exe");
    if native.is_file() {
        return Some(native);
    }
    let output = Command::new("where.exe").arg("amp").creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&output.stdout).lines().map(|l| PathBuf::from(l.trim())).find(|p| {
        p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("cmd"))
    })
}

/// What `amp usage` prints, run without a window or a prompt and stopped after a timeout. Its only
/// argument is fixed here; a shim goes through `cmd.exe`.
fn cli_usage(cli: &PathBuf) -> Result<String, Poll> {
    let is_cmd = cli.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd"));
    let mut command = if is_cmd {
        let mut c = Command::new("cmd.exe");
        c.args(["/d", "/c"]).arg(cli);
        c
    } else {
        Command::new(cli)
    };
    command.arg("usage").env("NO_COLOR", "1").creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let Some((success, stdout, stderr)) = run(&mut command, CLI_TIMEOUT) else { return Err(Poll::Failed("amp usage ne répond pas".into(), None)) };
    if success {
        return Ok(stdout);
    }
    Err(cli_error(&format!("{stdout}{stderr}")))
}

/// Runs `command`, reading both outputs while it runs so a full pipe cannot keep it from
/// finishing: whether it succeeded, and what it printed. None when it does not finish in time.
fn run(command: &mut Command, timeout: Duration) -> Option<(bool, String, String)> {
    let mut child = command.spawn().ok()?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(pipe) = pipe {
                let _ = pipe.take(256 * 1024).read_to_string(&mut text);
            }
            text
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some((status.success(), out.join().ok()?, err.join().ok()?)),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// A signed-out CLI asks for `amp login`: never signed in means nothing to show, an expired
/// session asks the user to sign in again.
fn cli_error(message: &str) -> Poll {
    let lower = message.to_ascii_lowercase();
    if lower.contains("amp login") || lower.contains("not logged in") {
        if !secrets_file().is_file() {
            return Poll::Absent;
        }
        return Poll::Failed("connexion expirée : lancez amp login".into(), None);
    }
    if lower.contains("offline") || lower.contains("network") {
        return Poll::Failed("hors ligne".into(), None);
    }
    Poll::Failed("amp usage a échoué".into(), None)
}

/// Access tokens are `[A-Za-z0-9_.-]`, which also keeps them safe in a header.
fn valid_token(token: &str) -> Option<String> {
    let token = token.trim();
    (!token.is_empty() && token.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))).then(|| token.to_string())
}

fn fetch(token: &str) -> Result<String, Poll> {
    let bearer = format!("Bearer {token}");
    let body = serde_json::json!({"method": "userDisplayBalanceInfo", "params": {}}).to_string();
    let headers = [("Authorization", bearer.as_str()), ("Content-Type", "application/json")];
    let response = crate::http::send("POST", HOST, PATH, "Moorlet/0.1", &headers, Some(body.as_bytes())).map_err(|_| Poll::Failed("hors ligne".into(), None))?;
    match response.status {
        200 => {}
        401 | 403 => return Err(Poll::Failed("clé AMP_API_KEY refusée".into(), None)),
        429 => return Err(Poll::Failed("trop de demandes : nouvel essai plus tard".into(), Some(response.retry_after.unwrap_or(0)))),
        s => return Err(Poll::Failed(format!("le service a répondu {s}"), None)),
    }
    let json: serde_json::Value = serde_json::from_str(&response.body).map_err(|_| Poll::Failed("réponse illisible".into(), None))?;
    display_text(&json).ok_or_else(|| Poll::Failed("réponse sans limites".into(), None))
}

/// `displayText` at the top level, or inside the RPC `result` envelope.
fn display_text(json: &serde_json::Value) -> Option<String> {
    std::iter::once(json).chain(json.get("result")).find_map(|v| v.get("displayText")?.as_str()).map(str::to_string)
}

/// A metered allowance read from one line: its label, the share used, and its reset (Unix ms).
type Row = (&'static str, f64, Option<u64>);

/// A subscription gives the agent allowance and, when it has one, the orb hours; otherwise the
/// daily Amp Free allowance. Paid credit balances have no cap to measure against and are left
/// out. `free_grant` turns the Amp Free dollars left today into the day's grant.
fn windows(text: &str, now: u64, free_grant: impl FnOnce(f64) -> f64) -> Option<Vec<crate::ai::Window>> {
    let lines: Vec<String> = text.lines().map(clean_line).collect();
    let rows = lines
        .iter()
        .find_map(|l| subscription(l, now))
        .or_else(|| lines.iter().find_map(|l| free(l, now)).map(|row| vec![row]))
        .or_else(|| {
            let remaining = lines.iter().find_map(|l| free_dollars_today(l))?;
            Some(vec![("Jour", used_of(remaining, free_grant(remaining))?, next_daily_reset(now))])
        })?;
    Some(rows.into_iter().map(|(label, used, resets_at)| window(label, used, resets_at)).collect())
}

/// Drops terminal colours, Markdown emphasis and the trailing settings link.
fn clean_line(line: &str) -> String {
    let mut clean = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // A CSI sequence: ESC [ parameters, then a final letter.
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            clean.push(c);
        }
    }
    let clean = clean.replace("**", "");
    clean.split(" - http").next().unwrap_or_default().trim().to_string()
}

/// `Amp <plan> Tier: agent usage $R of $L remaining, orb usage Xh of Yh … resets upon renewal in N
/// days`, or `Subscription <plan>: A% other usage and B% orb usage remaining - resets upon renewal
/// in N days`.
fn subscription(line: &str, now: u64) -> Option<Vec<Row>> {
    let lower = line.to_ascii_lowercase();
    let is_tier = lower.starts_with("amp ") && lower.contains(" tier:");
    let is_subscription = lower.starts_with("subscription ") || (lower.starts_with("amp ") && lower.contains(" subscription:"));
    if !is_tier && !is_subscription {
        return None;
    }
    let resets_at = period_end(&lower).or_else(|| renewal(&lower, now));
    if is_tier {
        let agent = numbers(after(&lower, "agent usage")?);
        let mut rows = vec![("Agent", used_of(*agent.first()?, *agent.get(1)?)?, resets_at)];
        let orb = after(&lower, "orb usage").map(numbers).unwrap_or_default();
        if let (Some(&remaining), Some(&limit)) = (orb.first(), orb.get(1))
            && let Some(used) = used_of(remaining, limit)
        {
            rows.push(("Orb", used, resets_at));
        }
        return Some(rows);
    }
    let remaining = numbers(line.split_once(':')?.1);
    Some(vec![("Agent", 100.0 - *remaining.first()?, resets_at), ("Orb", 100.0 - *remaining.get(1)?, resets_at)])
}

/// `Amp Free: X% remaining today (resets daily)`, or the older dollar form `Amp Free: $R/$T
/// remaining (replenishes +$r/hour)`, full again after `(T - R) / r` hours.
fn free(line: &str, now: u64) -> Option<Row> {
    let rest = line.strip_prefix("Amp Free:")?;
    let (amounts, details) = rest.split_once("remaining").unwrap_or((rest, ""));
    let amounts = numbers(amounts);
    if rest.contains('%') && amounts.len() == 1 {
        return Some(("Jour", 100.0 - amounts[0], next_daily_reset(now)));
    }
    let (remaining, total) = (*amounts.first()?, *amounts.get(1)?);
    let rate = after(details, "replenishes").and_then(|t| numbers(t).first().copied()).filter(|r| *r > 0.0);
    let resets_at = rate.map(|r| (total - remaining).max(0.0) / r).filter(|h| h.is_finite()).map(|hours| now + (hours * 3_600_000.0) as u64);
    Some(("Jour", used_of(remaining, total)?, resets_at))
}

/// `Individual credits: $5 remaining (includes $5 Amp Free remaining today; resets daily)`: the
/// Amp Free dollars left today, without the grant.
fn free_dollars_today(line: &str) -> Option<f64> {
    let lower = line.to_ascii_lowercase();
    let (before, _) = lower.split_once("amp free remaining today")?;
    numbers(before.rsplit_once("includes")?.1).first().copied()
}

/// Amp Free refills at 8 PM in New York: midnight UTC under daylight saving time (second Sunday of
/// March to first Sunday of November), 1 AM otherwise.
fn next_daily_reset(now: u64) -> Option<u64> {
    let today = (now / DAY_MS) as i64;
    (today - 1..=today + 1)
        .map(|day| (day + 1) as u64 * DAY_MS + if new_york_daylight_saving(day) { 0 } else { 3_600_000 })
        .find(|reset| *reset > now)
}

/// Whether 8 PM of this day, in days since 1970-01-01, falls under US daylight saving time. Both
/// switches happen at 2 AM, before 8 PM.
fn new_york_daylight_saving(day: i64) -> bool {
    let year = civil_year(day);
    let nth_sunday = |month: i64, nth: i64| {
        let first = days_from_civil(year, month, 1);
        // 1970-01-01 was a Thursday; 0 is Sunday.
        let weekday = (first + 4).rem_euclid(7);
        first + (7 - weekday) % 7 + 7 * (nth - 1)
    };
    (nth_sunday(3, 2)..nth_sunday(11, 1)).contains(&day)
}

/// Howard Hinnant's `days_from_civil`.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// The year of a day since 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil_year(days: i64) -> i64 {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let month_index = (5 * doy + 2) / 153;
    yoe + era * 400 + if month_index >= 10 { 1 } else { 0 }
}

fn used_of(remaining: f64, limit: f64) -> Option<f64> {
    (limit > 0.0).then(|| (limit - remaining) / limit * 100.0)
}

fn after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    text.find(marker).map(|i| &text[i + marker.len()..])
}

/// `period 2026-09-01 to 2026-10-01`: the renewal is the end date, at UTC midnight.
fn period_end(lower: &str) -> Option<u64> {
    let (_, end) = after(lower, "period ")?.split_once(" to ")?;
    parse_iso8601(&format!("{}T00:00:00Z", end.get(..10)?))
}

/// `resets upon renewal in N days` (or months, counted as 30 days).
fn renewal(lower: &str, now: u64) -> Option<u64> {
    let mut words = after(lower, "renewal in")?.split_whitespace();
    let count = *numbers(words.next()?).first()?;
    let unit = words.next()?;
    let days = if unit.starts_with("month") {
        count * 30.0
    } else if unit.starts_with("day") {
        count
    } else {
        return None;
    };
    Some(now + (days * DAY_MS as f64) as u64)
}

/// Every decimal number of `text` in order, thousands separators ignored.
fn numbers(text: &str) -> Vec<f64> {
    let mut found = Vec::new();
    let mut current = String::new();
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() || (c == '.' && !current.is_empty() && !current.contains('.')) {
            current.push(c);
        } else if c == ',' && !current.is_empty() {
            continue;
        } else if !current.is_empty() {
            if let Ok(value) = current.trim_end_matches('.').parse() {
                found.push(value);
            }
            current.clear();
        }
    }
    found
}

fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> u64 {
        parse_iso8601("2026-09-30T12:00:00Z").unwrap()
    }

    fn no_grant(_: f64) -> f64 {
        unreachable!("no Amp Free dollars in this text")
    }

    fn rows(text: &str, grant: impl FnOnce(f64) -> f64) -> Vec<(String, f64, Option<u64>)> {
        windows(text, now(), grant).unwrap().into_iter().map(|w| (w.label, (w.percent * 1000.0).round() / 1000.0, w.resets_at)).collect()
    }

    #[test]
    fn amp_free_is_a_daily_window() {
        let found = rows("Signed in as me\nAmp Free: 62% remaining today (resets daily) - https://ampcode.com/settings", no_grant);
        assert_eq!(found, vec![("Jour".into(), 38.0, parse_iso8601("2026-10-01T00:00:00Z"))]);
        let found = rows("Individual credits: $5 remaining (includes $3.75 Amp Free remaining today; resets daily)", |_| 5.0);
        assert_eq!(found[0].1, 25.0);
        let found = rows("**Amp Free:** $7.50/$10 remaining (replenishes +$0.50/hour)", no_grant);
        assert_eq!(found, vec![("Jour".into(), 25.0, Some(now() + 5 * 3_600_000))]);
    }

    #[test]
    fn subscriptions_fill_agent_and_orb() {
        let found = rows("Subscription Megawatt: 97% other usage and 100% orb usage remaining - resets upon renewal in 29 days", no_grant);
        assert_eq!(found, vec![("Agent".into(), 3.0, Some(now() + 29 * DAY_MS)), ("Orb".into(), 0.0, Some(now() + 29 * DAY_MS))]);
        let found = rows("Amp Megawatt Tier: agent usage $150.25 of $200 remaining, orb usage 30h of 40h a1.small orb hours remaining, period 2026-09-15 to 2026-10-15", no_grant);
        assert_eq!(found, vec![("Agent".into(), 24.875, parse_iso8601("2026-10-15T00:00:00Z")), ("Orb".into(), 25.0, parse_iso8601("2026-10-15T00:00:00Z"))]);
        assert!(windows("Individual credits: $42.00 remaining", now(), no_grant).is_none());
    }

    #[test]
    fn daily_reset_follows_new_york_time() {
        let at = |t: &str| parse_iso8601(t).unwrap();
        assert_eq!(next_daily_reset(at("2026-07-01T00:00:01Z")), Some(at("2026-07-02T00:00:00Z")));
        assert_eq!(next_daily_reset(at("2026-12-15T00:30:00Z")), Some(at("2026-12-15T01:00:00Z")));
        assert!(!new_york_daylight_saving(days_from_civil(2026, 3, 7)));
        assert!(new_york_daylight_saving(days_from_civil(2026, 3, 8)));
        assert!(!new_york_daylight_saving(days_from_civil(2026, 11, 1)));
        assert_eq!(civil_year(days_from_civil(2024, 12, 31)), 2024);
        assert_eq!(civil_year(days_from_civil(2025, 1, 1)), 2025);
    }

    #[test]
    fn tokens_and_display_text() {
        assert!(valid_token("abc\r\nX: y").is_none());
        assert_eq!(valid_token(" sgamp_abc.1-2 ").as_deref(), Some("sgamp_abc.1-2"));
        let wrapped = serde_json::json!({"ok": true, "result": {"displayText": "Amp Free: 50% remaining"}});
        assert_eq!(display_text(&wrapped).as_deref(), Some("Amp Free: 50% remaining"));
        assert_eq!(clean_line("\u{1b}[1mAmp Free:\u{1b}[0m 10% remaining - https://ampcode.com/settings"), "Amp Free: 10% remaining");
    }

    #[test]
    #[ignore]
    fn live() {
        match poll() {
            Poll::Read(found) => found.iter().for_each(|w| println!("{}: {:.1}% reset {:?}", w.label, w.percent, w.resets_at)),
            Poll::Absent => println!("Absent"),
            Poll::Failed(message, wait) => println!("Failed: {message} (wait {wait:?})"),
        }
    }
}
