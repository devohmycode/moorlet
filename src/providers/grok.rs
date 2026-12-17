//! Grok Build: the billing panel its own `/usage` command shows, read from the CLI chat proxy with
//! the session the CLI stored in `~/.grok/auth.json`.
//!
//! The CLI owns that file and renews its session itself. When the proxy refuses the stored token,
//! the CLI is asked to run `grok models`, which needs a valid token but spends nothing, and the
//! file is read again: Moorlet never renews nor writes the session itself.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Poll, home, parse_iso8601, window};

const HOST: &str = "cli-chat-proxy.grok.com";
const PATH: &str = "/v1/billing?format=credits";
/// The fixed marker the proxy uses to route requests carrying a CLI user token.
const TOKEN_AUTH: &str = "xai-grok-cli";
/// Sent only when the installed CLI cannot tell its own version.
const DEFAULT_VERSION: &str = "1.0.0";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn poll() -> Poll {
    let Some(path) = auth_path() else { return Poll::Absent };
    poll_at(&path, None)
}

/// A profile's account: the sign-in in `dir`, as the CLI keeps it when `GROK_HOME` points there;
/// a renewal runs the CLI with that variable set.
pub fn poll_in(dir: &Path) -> Poll {
    poll_at(&dir.join("auth.json"), Some(dir))
}

fn poll_at(path: &Path, grok_home: Option<&Path>) -> Poll {
    let path = path.to_path_buf();
    let Some(session) = read_session(&path) else { return Poll::Absent };
    match fetch(&session) {
        Fetch::Refused => {
            // Without a refresh token the CLI would open a browser to sign in again, which a
            // background reader must never cause.
            if !session.can_refresh {
                return expired();
            }
            run_cli(&cli_path(), &["models"], Duration::from_secs(30), grok_home);
            match read_session(&path) {
                Some(renewed) if renewed.token != session.token => match fetch(&renewed) {
                    Fetch::Refused => expired(),
                    Fetch::Done(poll) => poll,
                },
                _ => expired(),
            }
        }
        Fetch::Done(poll) => poll,
    }
}

fn expired() -> Poll {
    Poll::Failed("connexion expirée : lancez grok login".into(), None)
}

/// A usable xAI sign-in from `auth.json`.
struct Session {
    token: String,
    user_id: String,
    /// The CLI can renew this session silently, without a browser.
    can_refresh: bool,
}

/// `$GROK_HOME\auth.json`, otherwise `~\.grok\auth.json`.
fn auth_path() -> Option<PathBuf> {
    let Some(dir) = environment("GROK_HOME") else { return Some(home().join(".grok").join("auth.json")) };
    let dir = match dir.strip_prefix("~/").or_else(|| dir.strip_prefix("~\\")) {
        Some(tail) => home().join(tail),
        None if dir == "~" => home(),
        // A relative folder would depend on where Moorlet was started from.
        None => Some(PathBuf::from(&dir)).filter(|p| p.is_absolute())?,
    };
    Some(dir.join("auth.json"))
}

fn read_session(path: &Path) -> Option<Session> {
    select_session(&std::fs::read_to_string(path).ok()?)
}

/// `auth.json` can also hold corporate OIDC tokens and plain API keys; only the xAI sign-in scopes
/// belong at the billing endpoint. The one that expires last wins.
fn select_session(content: &str) -> Option<Session> {
    let entries: serde_json::Map<String, Value> = serde_json::from_str(content).ok()?;
    entries
        .iter()
        .filter(|(scope, _)| scope.as_str() == "https://accounts.x.ai/sign-in" || scope.strip_prefix("https://auth.x.ai::").is_some_and(|client| !client.is_empty()))
        .map(|(_, entry)| entry)
        .filter(|entry| entry["key"].as_str().is_some_and(|key| !key.trim().is_empty()))
        .max_by_key(|entry| entry["expires_at"].as_str().and_then(parse_iso8601).unwrap_or(0))
        .map(|entry| Session {
            token: entry["key"].as_str().unwrap_or_default().trim().to_string(),
            user_id: entry["user_id"].as_str().unwrap_or_default().trim().to_string(),
            can_refresh: entry["refresh_token"].as_str().is_some_and(|t| !t.trim().is_empty()),
        })
}

enum Fetch {
    /// The proxy refused the token (401 or 403).
    Refused,
    Done(Poll),
}

fn fetch(session: &Session) -> Fetch {
    let bearer = format!("Bearer {}", session.token);
    let version = client_version();
    let mut headers = vec![("Authorization", bearer.as_str()), ("X-XAI-Token-Auth", TOKEN_AUTH), ("x-grok-client-mode", "cli"), ("x-grok-client-version", version.as_str())];
    if !session.user_id.is_empty() {
        headers.push(("x-userid", session.user_id.as_str()));
    }
    let response = match crate::http::request(HOST, PATH, "Moorlet/0.1", &headers) {
        Ok(r) => r,
        Err(_) => return Fetch::Done(Poll::Failed("hors ligne".into(), None)),
    };
    Fetch::Done(match response.status {
        200 => match serde_json::from_str::<Value>(&response.body) {
            Ok(body) => windows(&body).map(Poll::Read).unwrap_or_else(|| Poll::Failed("réponse sans limites".into(), None)),
            Err(_) => Poll::Failed("réponse illisible".into(), None),
        },
        401 | 403 => return Fetch::Refused,
        429 => Poll::Failed("trop de demandes : nouvel essai plus tard".into(), Some(response.retry_after.unwrap_or(0))),
        s => Poll::Failed(format!("le service a répondu {s}"), None),
    })
}

/// Grok spends one pool per billing period (a week, or a month), which Chat, Imagine, Voice, Build
/// and the API all draw from, then on-demand credits once the pool is spent.
fn windows(body: &Value) -> Option<Vec<crate::ai::Window>> {
    let config = body.get("config")?;
    let period = &config["currentPeriod"];
    let end = period.get("end").filter(|e| !e.is_null());
    // The proxy speaks protobuf JSON, which drops zero values: right after a reset a full period
    // arrives without `creditUsagePercent`. That is 0% spent.
    let percent = config["creditUsagePercent"].as_f64().or(end.map(|_| 0.0))?;
    let resets_at = end.and_then(period_end);
    let period_type = period["type"].as_str().or(period["periodType"].as_str()).unwrap_or_default();
    let label = if period_type.to_ascii_lowercase().contains("monthly") { "Mois" } else { "Semaine" };
    let mut found = vec![window(label, percent, resets_at)];
    if let Some(credits) = on_demand(body, config) {
        found.push(window("Crédits", credits, None));
    }
    Some(found)
}

/// The share of the on-demand cap spent, only once some is: an untouched cap is not spending.
fn on_demand(body: &Value, config: &Value) -> Option<f64> {
    if body["onDemandEnabled"].as_bool() == Some(false) {
        return None;
    }
    let cap = cents(&config["onDemandCap"])?;
    let used = cents(&config["onDemandUsed"]).unwrap_or(0.0);
    (cap > 0.0 && used > 0.0).then(|| used / cap * 100.0)
}

/// Cents as a number or a decimal string, bare or wrapped in `{"val": …}` (absent means 0).
fn cents(value: &Value) -> Option<f64> {
    let value = match value {
        Value::Object(o) => o.get("val").unwrap_or(&Value::Null),
        v => v,
    };
    let cents = match value {
        Value::Null => 0.0,
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    cents.is_finite().then_some(cents)
}

/// An RFC 3339 time, or, as proto3 JSON also allows, a number of seconds (or milliseconds).
fn period_end(value: &Value) -> Option<u64> {
    match value {
        Value::String(text) => parse_iso8601(text),
        Value::Number(n) => {
            let n = n.as_f64()?;
            let ms = if n > 100_000_000_000.0 { n } else { n * 1000.0 };
            (ms > 0.0 && ms < 1e16).then_some(ms as u64)
        }
        _ => None,
    }
}

/// The version the proxy expects: `$GROK_CLIENT_VERSION`, otherwise what `grok version` prints.
/// Only a version found is kept, so a CLI installed later is still asked.
fn client_version() -> String {
    static VERSION: OnceLock<String> = OnceLock::new();
    if let Some(v) = VERSION.get() {
        return v.clone();
    }
    let found = environment("GROK_CLIENT_VERSION").or_else(|| run_cli(&cli_path(), &["version"], Duration::from_secs(5), None).and_then(|out| first_version(&out)));
    match found {
        Some(v) => VERSION.get_or_init(|| v).clone(),
        None => DEFAULT_VERSION.to_string(),
    }
}

/// The first `major.minor.patch` in the CLI's output.
fn first_version(text: &str) -> Option<String> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .map(|t| t.trim_matches('.'))
        .find(|t| {
            let parts: Vec<&str> = t.split('.').collect();
            parts.len() >= 3 && parts[..3].iter().all(|p| !p.is_empty())
        })
        .map(str::to_string)
}

/// The CLI on `PATH`: the official installer's real executable first (in `~\.grok\bin`), then an
/// npm shim, which costs an extra `cmd.exe`.
fn cli_path() -> String {
    static FOUND: OnceLock<String> = OnceLock::new();
    if let Some(p) = FOUND.get() {
        return p.clone();
    }
    for name in ["grok.exe", "grok.cmd", "grok.ps1", "grok"] {
        let Ok(output) = Command::new("where.exe").arg(name).creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stderr(Stdio::null()).output() else { continue };
        let first = String::from_utf8_lossy(&output.stdout).lines().next().map(|l| l.trim().to_string()).unwrap_or_default();
        if output.status.success() && !first.is_empty() {
            return FOUND.get_or_init(|| first).clone();
        }
    }
    "grok.cmd".to_string()
}

/// Runs the CLI with fixed arguments, without a window or a prompt, and returns its output when it
/// succeeds within `timeout`; it is stopped otherwise. A shim goes through its own interpreter, and
/// no argument comes from outside this file.
fn run_cli(path: &str, args: &[&str], timeout: Duration, grok_home: Option<&Path>) -> Option<String> {
    let lower = path.to_lowercase();
    let mut command = if lower.ends_with(".cmd") || lower.ends_with(".bat") {
        let mut c = Command::new("cmd.exe");
        c.args(["/d", "/c"]).arg(path);
        c
    } else if lower.ends_with(".ps1") {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(path);
        c
    } else {
        Command::new(path)
    };
    if let Some(dir) = grok_home {
        command.env("GROK_HOME", dir);
    }
    let mut child = command.args(args).creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    // Read while the CLI runs, so a full pipe cannot keep it from finishing.
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.take(64 * 1024).read_to_string(&mut text);
        text
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return reader.join().ok(),
            Ok(Some(_)) => return None,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_xai_session_expiring_last_wins() {
        let content = r#"{
            "https://auth.x.ai::old": {"key": "older", "expires_at": "2026-01-01T00:00:00Z"},
            "https://auth.x.ai::new": {"key": "newer", "user_id": "u", "refresh_token": "r", "expires_at": "2026-06-01T00:00:00Z"},
            "https://auth.x.ai::blank": {"key": "  ", "expires_at": "2027-01-01T00:00:00Z"},
            "https://auth.x.ai.example.com::c": {"key": "lookalike", "expires_at": "2099-01-01T00:00:00Z"},
            "xai::api_key": {"key": "api-key"}
        }"#;
        let session = select_session(content).unwrap();
        assert_eq!(session.token, "newer");
        assert!(session.can_refresh);
        assert!(!select_session(r#"{"https://accounts.x.ai/sign-in":{"key":"t"}}"#).unwrap().can_refresh);
        assert!(select_session("not json").is_none());
    }

    #[test]
    fn the_pool_and_spent_credits_are_read() {
        let body: Value = serde_json::from_str(r#"{"config":{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-09-27T13:10:00.412622+00:00"},"creditUsagePercent":48.0,"onDemandCap":{"val":"5000"},"onDemandUsed":{"val":1250}}}"#).unwrap();
        let found = windows(&body).unwrap();
        assert_eq!((found[0].label.as_str(), found[0].percent), ("Semaine", 48.0));
        assert!(found[0].resets_at.is_some());
        assert_eq!((found[1].label.as_str(), found[1].percent), ("Crédits", 25.0));
        // Right after a reset the zero percentage is left out.
        let fresh: Value = serde_json::from_str(r#"{"config":{"currentPeriod":{"periodType":"monthly","end":1790000000},"onDemandCap":{"val":0}}}"#).unwrap();
        let found = windows(&fresh).unwrap();
        assert_eq!((found.len(), found[0].label.as_str(), found[0].percent, found[0].resets_at), (1, "Mois", 0.0, Some(1_790_000_000_000)));
        assert!(windows(&serde_json::json!({"config": {}})).is_none());
    }

    #[test]
    fn a_version_is_picked_out_of_the_output() {
        assert_eq!(first_version("grok 1.24.3 (abc1234)").as_deref(), Some("1.24.3"));
        assert_eq!(first_version("no version"), None);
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
