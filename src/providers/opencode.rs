//! OpenCode Go: the subscription's three meters (five hours, week, month), as the opencode.ai
//! console shows them. OpenCode itself keeps no sign-in for the console, so the workspace and its
//! session cookie come from where the OpenCode Go usage tools keep them: the environment
//! (OPENCODE_GO_WORKSPACE_ID and OPENCODE_GO_AUTH_COOKIE) or one of their JSON config files.

use std::path::PathBuf;

use serde_json::Value;

use super::{Poll, home, parse_iso8601, read_json, window};

const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

/// The console workspace and the cookie that opens it.
struct SignIn {
    workspace: String,
    cookie: String,
}

pub fn poll() -> Poll {
    let Some(sign_in) = sign_in() else { return Poll::Absent };
    let cookie = cookie_header(&sign_in.cookie);
    let headers = [("Accept", "application/json"), ("x-org-id", sign_in.workspace.as_str()), ("Cookie", cookie.as_str())];
    let response = match crate::http::request("opencode.ai", "/console/api/go/status", AGENT, &headers) {
        Ok(r) => r,
        Err(_) => return Poll::Failed("hors ligne".into(), None),
    };
    if response.status != 200 {
        return failure(&response);
    }
    let Ok(body) = serde_json::from_str::<Value>(&response.body) else { return Poll::Failed("réponse illisible".into(), None) };
    match windows(&body) {
        Some(windows) => Poll::Read(windows),
        None => Poll::Failed("pas d'abonnement Go actif".into(), None),
    }
}

/// Why a request was refused, in the words Moorlet uses for every service.
fn failure(response: &crate::http::Response) -> Poll {
    match response.status {
        401 | 403 => Poll::Failed("connexion refusée : renouvelez le cookie OpenCode".into(), None),
        429 => Poll::Failed("trop de demandes : nouvel essai plus tard".into(), Some(response.retry_after.unwrap_or(0))),
        s => Poll::Failed(format!("le service a répondu {s}"), None),
    }
}

/// The three meters, or None when the account has no active Go subscription or a meter is not
/// readable. The month runs to the end of the subscription period.
fn windows(body: &Value) -> Option<Vec<crate::ai::Window>> {
    let access = &body["access"];
    let meters = &access["meters"];
    Some(vec![
        meter("Session (5 h)", &meters["fiveHour"], &meters["fiveHour"]["resetsAt"])?,
        meter("Semaine", &meters["week"], &meters["week"]["resetsAt"])?,
        meter("Mois", &meters["month"], &access["endsAt"])?,
    ])
}

/// One meter: amounts in micro-cents, sent as strings (JavaScript BigInts). A rolling window
/// not used yet has no reset time; a reset time that is there must be readable.
fn meter(label: &str, meter: &Value, resets_at: &Value) -> Option<crate::ai::Window> {
    let limit: u128 = meter["limitMicroCents"].as_str()?.parse().ok()?;
    let used: u128 = meter["usedMicroCents"].as_str()?.parse().ok()?;
    let resets_at = match resets_at {
        Value::Null => None,
        value => Some(parse_iso8601(value.as_str()?)?),
    };
    let percent = if limit == 0 { 0.0 } else { used as f64 / limit as f64 * 100.0 };
    Some(window(label, percent, resets_at))
}

/// The Cookie header: the value as given when it already names its cookie, else the bare value of
/// the older "auth" cookie (which may end in '=' padding, so '=' alone does not mean it is named).
fn cookie_header(cookie: &str) -> String {
    let named = cookie.split(';').map(str::trim_start).any(|part| part.starts_with("auth=") || part.starts_with("__Host-console_session="));
    if named { cookie.to_string() } else { format!("auth={cookie}") }
}

/// The sign-in from the environment first, then from the first config file that holds one.
fn sign_in() -> Option<SignIn> {
    if let (Some(workspace), Some(cookie)) = (env("OPENCODE_GO_WORKSPACE_ID"), env("OPENCODE_GO_AUTH_COOKIE"))
        && let Some(sign_in) = checked(workspace, cookie)
    {
        return Some(sign_in);
    }
    config_paths().iter().find_map(|path| {
        let config = read_json(path)?;
        let field = |names: &[&str]| names.iter().find_map(|name| config[*name].as_str()).map(|s| s.trim().to_string());
        checked(field(&["workspace_id", "workspaceId", "workspaceID"])?, field(&["auth_cookie", "authCookie", "cookie"])?)
    })
}

/// The sign-in when both parts are safe to send: a workspace id of letters, digits, '_' and '-'
/// only, and a cookie without a line break (either could otherwise add a header of its own).
fn checked(workspace: String, cookie: String) -> Option<SignIn> {
    let workspace_ok = !workspace.is_empty() && workspace.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    let cookie_ok = !cookie.is_empty() && !cookie.contains(['\r', '\n']);
    (workspace_ok && cookie_ok).then_some(SignIn { workspace, cookie })
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Where the OpenCode Go usage tools keep their config, in the order they are tried.
fn config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(file) = env("OPENCODE_GO_CONFIG_FILE") {
        paths.push(PathBuf::from(file));
    }
    if let Some(app_data) = env("APPDATA") {
        paths.push(PathBuf::from(app_data).join("opencode-go").join("config.json"));
    }
    let mut config_dirs = Vec::new();
    if let Some(dir) = env("XDG_CONFIG_HOME") {
        config_dirs.push(PathBuf::from(dir));
    }
    config_dirs.push(home().join(".config"));
    for dir in config_dirs {
        paths.push(dir.join("opencode-bar").join("opencode-go.json"));
        paths.push(dir.join("opencode-quota").join("opencode-go.json"));
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = r#"{"access":{"endsAt":"2026-10-01T00:00:00.000Z","meters":{
        "fiveHour":{"limitMicroCents":"2000000000","usedMicroCents":"250000000","resetsAt":"2026-09-17T05:00:00.000Z"},
        "week":{"limitMicroCents":"10000000000","usedMicroCents":"4500000000","resetsAt":null},
        "month":{"limitMicroCents":"20000000000","usedMicroCents":"12000000000"}}}}"#;

    #[test]
    fn reads_the_three_meters() {
        let read = windows(&serde_json::from_str(STATUS).unwrap()).unwrap();
        let summary: Vec<(&str, f64, bool)> = read.iter().map(|w| (w.label.as_str(), w.percent, w.resets_at.is_some())).collect();
        assert_eq!(summary, [("Session (5 h)", 12.5, true), ("Semaine", 45.0, false), ("Mois", 60.0, true)]);
        assert!(windows(&serde_json::from_str(r#"{"access":null}"#).unwrap()).is_none());
        assert!(windows(&serde_json::from_str(&STATUS.replace("250000000", "1.5")).unwrap()).is_none());
    }

    #[test]
    fn names_the_cookie_and_refuses_injection() {
        assert_eq!(cookie_header("token=="), "auth=token==");
        assert_eq!(cookie_header("theme=dark; __Host-console_session=abc"), "theme=dark; __Host-console_session=abc");
        assert!(checked("wrk_01-test".into(), "auth=abc".into()).is_some());
        assert!(checked("../other".into(), "auth=abc".into()).is_none());
        assert!(checked("wrk".into(), "auth=abc\r\nX-Test: injected".into()).is_none());
    }

    #[test]
    #[ignore = "reads the OpenCode Go sign-in and calls opencode.ai"]
    fn live() {
        match poll() {
            Poll::Read(windows) => {
                for w in windows {
                    println!("{} : {:.1} %, reset {:?}", w.label, w.percent, w.resets_at);
                }
            }
            Poll::Absent => println!("absent"),
            Poll::Failed(message, wait) => println!("échec : {message} ({wait:?})"),
        }
    }
}
