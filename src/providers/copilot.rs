//! GitHub Copilot: the monthly quotas the Copilot clients read from GitHub's entitlement endpoint,
//! with the token the Copilot CLI would use, found the same way it finds it.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Poll, home, parse_iso8601, window};

/// Honoured by the Copilot CLI in this order, ahead of any stored sign-in.
const TOKEN_ENVIRONMENT: [&str; 3] = ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"];
/// Credential Manager entries the Copilot CLI writes after `/login`.
const COPILOT_CREDENTIALS: &str = "copilot-cli*";
/// The active account of the GitHub CLI, which the Copilot CLI falls back to.
const GH_CREDENTIAL: &str = "gh:github.com:";
/// Keys of the Copilot CLI's `copilot_tokens` for github.com accounts.
const GITHUB_ACCOUNT: &str = "https://github.com:";

/// The metered quotas, the one that runs out first on paid plans first.
const QUOTAS: [(&str, &str); 3] =
    [("premium_interactions", "Mois, premium"), ("chat", "Mois, chat"), ("completions", "Mois, complétions")];

pub fn poll() -> Poll {
    let Some(token) = token() else { return Poll::Absent };
    read(&token)
}

/// A profile's account: the token kept in `dir`, a Copilot CLI folder (`COPILOT_HOME`, its
/// `config.json`) or a GitHub CLI folder (`GH_CONFIG_DIR`, its `hosts.yml`, whose account's token
/// may be in Credential Manager).
pub fn poll_in(dir: &Path) -> Poll {
    let from_hosts = || {
        let hosts = std::fs::read_to_string(dir.join("hosts.yml")).ok()?;
        hosts_token(&hosts).or_else(|| generic_credential(&format!("{GH_CREDENTIAL}{}", hosts_user(&hosts)?)).and_then(|t| valid_token(&t)))
    };
    let token = std::fs::read_to_string(dir.join("config.json")).ok().and_then(|c| config_token(&c)).or_else(from_hosts);
    match token {
        Some(token) => read(&token),
        None => Poll::Absent,
    }
}

/// The `user` of the `github.com` host in the GitHub CLI's `hosts.yml`: GitHub logins are letters,
/// digits and dashes, which also keeps the Credential Manager name it goes into plain.
fn hosts_user(hosts: &str) -> Option<String> {
    let mut in_github = false;
    for line in hosts.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            in_github = line.trim_end() == "github.com:";
            continue;
        }
        // The host's own `user`, not one under its `users:` list (indented deeper).
        let indent = line.len() - line.trim_start().len();
        if let Some(value) = line.trim().strip_prefix("user:")
            && in_github
            && indent <= 4
        {
            let user = value.trim().trim_matches(|c| c == '"' || c == '\'');
            return (!user.is_empty() && user.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then(|| user.to_string());
        }
    }
    None
}

/// Asks GitHub for the quotas of the account whose token is `token`.
fn read(token: &str) -> Poll {
    let authorization = format!("token {token}");
    let headers = [("Authorization", authorization.as_str()), ("Accept", "application/json")];
    let response = match crate::http::request("api.github.com", "/copilot_internal/user", "Moorlet/0.1", &headers) {
        Ok(r) => r,
        Err(_) => return Poll::Failed("hors ligne".into(), None),
    };
    if response.status != 200 {
        return failure(response.status, response.retry_after);
    }
    let Ok(user) = serde_json::from_str::<Value>(&response.body) else { return Poll::Failed("réponse illisible".into(), None) };
    let windows = windows(&user);
    if windows.is_empty() {
        // Every quota is unlimited: nothing is metered.
        return Poll::Failed("aucun quota limité".into(), None);
    }
    Poll::Read(windows)
}

fn failure(status: u32, retry_after: Option<u64>) -> Poll {
    match status {
        401 | 403 => Poll::Failed("connexion refusée : reconnectez Copilot".into(), None),
        429 => Poll::Failed("trop de demandes : nouvel essai plus tard".into(), Some(retry_after.unwrap_or(0))),
        s => Poll::Failed(format!("le service a répondu {s}"), None),
    }
}

/// One window per limited quota. Paid plans only meter premium requests; the free plan meters
/// chat and completions. All of them reset together, at the start of the month.
fn windows(user: &Value) -> Vec<crate::ai::Window> {
    let reset = user["quota_reset_date_utc"]
        .as_str()
        .and_then(parse_iso8601)
        .or_else(|| date_only(user["quota_reset_date"].as_str()?))
        .or_else(|| date_only(user["limited_user_reset_date"].as_str()?));
    QUOTAS.iter().filter_map(|(id, label)| Some(window(label, used_percent(user, id)?, reset))).collect()
}

fn used_percent(user: &Value, id: &str) -> Option<f64> {
    if let Some(quota) = user["quota_snapshots"].get(id) {
        if quota["unlimited"].as_bool() == Some(true) || quota["entitlement"].as_f64().is_some_and(|total| total <= 0.0) {
            return None;
        }
        return quota["percent_remaining"].as_f64().filter(|v| v.is_finite()).map(|remaining| 100.0 - remaining);
    }
    // The older free-plan shape: allowances, and what is left of them.
    let total = user["monthly_quotas"][id].as_f64()?;
    let remaining = user["limited_user_quotas"][id].as_f64()?;
    (total > 0.0 && remaining.is_finite()).then(|| (1.0 - remaining / total) * 100.0)
}

/// "2026-10-01" is midnight UTC that day.
fn date_only(date: &str) -> Option<u64> {
    let date = date.trim();
    if date.len() == 10 { parse_iso8601(&format!("{date}T00:00:00Z")) } else { parse_iso8601(date) }
}

// ---------- The sign-in ----------

/// The token the Copilot CLI would use: the environment, then its own sign-in (Credential
/// Manager, or its config file when no store was available), then the GitHub CLI's account.
fn token() -> Option<String> {
    TOKEN_ENVIRONMENT
        .iter()
        .find_map(|name| environment(name))
        .and_then(|t| valid_token(&t))
        .or_else(|| credentials_matching(COPILOT_CREDENTIALS).iter().find_map(|t| valid_token(t)))
        .or_else(|| config_token(&std::fs::read_to_string(copilot_home().join("config.json")).ok()?))
        .or_else(|| generic_credential(GH_CREDENTIAL).and_then(|t| valid_token(&t)))
        .or_else(|| hosts_token(&std::fs::read_to_string(gh_hosts_path()?).ok()?))
}

/// GitHub tokens are `[A-Za-z0-9_]`, which also keeps them safe in a header.
fn valid_token(token: &str) -> Option<String> {
    let token = token.trim();
    (!token.is_empty() && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).then(|| token.to_string())
}

fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn copilot_home() -> PathBuf {
    environment("COPILOT_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".copilot"))
}

fn gh_hosts_path() -> Option<PathBuf> {
    let dir = match environment("GH_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(environment("APPDATA")?).join("GitHub CLI"),
    };
    Some(dir.join("hosts.yml"))
}

/// The token of the last account signed in to the Copilot CLI, else of any github.com account.
/// The CLI starts `config.json` with `//` comment lines, which JSON does not allow.
fn config_token(config: &str) -> Option<String> {
    let json: String = config.lines().filter(|line| !line.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    let config: Value = serde_json::from_str(&json).ok()?;
    let tokens = config["copilot_tokens"].as_object()?;
    let preferred = config["last_logged_in_user"]["login"].as_str().and_then(|login| tokens.get(&format!("{GITHUB_ACCOUNT}{login}")));
    preferred
        .into_iter()
        .chain(tokens.iter().filter(|(key, _)| key.starts_with(GITHUB_ACCOUNT)).map(|(_, token)| token))
        .find_map(|token| valid_token(token.as_str()?))
}

/// The `oauth_token` of the `github.com` host, there when the GitHub CLI keeps its token in plain
/// text rather than in Credential Manager.
fn hosts_token(hosts: &str) -> Option<String> {
    let mut in_github = false;
    for line in hosts.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            in_github = line.trim_end() == "github.com:";
            continue;
        }
        if let Some(value) = line.trim().strip_prefix("oauth_token:")
            && in_github
        {
            return valid_token(value.trim().trim_matches(|c| c == '"' || c == '\''));
        }
    }
    None
}

// ---------- Windows Credential Manager (read only) ----------

#[repr(C)]
struct Credential {
    flags: u32,
    kind: u32,
    target_name: *mut u16,
    comment: *mut u16,
    last_written: u64,
    blob_size: u32,
    blob: *mut u8,
    persist: u32,
    attribute_count: u32,
    attributes: *mut c_void,
    target_alias: *mut u16,
    user_name: *mut u16,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn CredReadW(target: *const u16, kind: u32, flags: u32, credential: *mut *mut Credential) -> i32;
    fn CredEnumerateW(filter: *const u16, flags: u32, count: *mut u32, credentials: *mut *mut *mut Credential) -> i32;
    fn CredFree(buffer: *mut c_void);
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The secret of the generic credential `target`, as text. Droid reads its key this way too.
pub(super) fn generic_credential(target: &str) -> Option<String> {
    const GENERIC: u32 = 1;
    let target = wide(target);
    let mut credential: *mut Credential = std::ptr::null_mut();
    if unsafe { CredReadW(target.as_ptr(), GENERIC, 0, &mut credential) } == 0 || credential.is_null() {
        return None;
    }
    let text = unsafe { blob_text(&*credential) };
    unsafe { CredFree(credential as *mut c_void) };
    text
}

/// The secrets of every credential whose target matches `filter` (a `*` ends it).
fn credentials_matching(filter: &str) -> Vec<String> {
    let filter = wide(filter);
    let mut count = 0u32;
    let mut credentials: *mut *mut Credential = std::ptr::null_mut();
    if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut credentials) } == 0 || credentials.is_null() {
        return Vec::new();
    }
    let texts = unsafe { std::slice::from_raw_parts(credentials, count as usize).iter().filter_map(|c| blob_text(&**c)).collect() };
    unsafe { CredFree(credentials as *mut c_void) };
    texts
}

unsafe fn blob_text(credential: &Credential) -> Option<String> {
    if credential.blob.is_null() || credential.blob_size == 0 {
        return None;
    }
    decode_blob(unsafe { std::slice::from_raw_parts(credential.blob, credential.blob_size as usize) })
}

/// Tools store the secret as UTF-8 or, for some, UTF-16.
fn decode_blob(bytes: &[u8]) -> Option<String> {
    let utf16 = bytes.len().is_multiple_of(2) && bytes.iter().skip(1).step_by(2).all(|b| *b == 0);
    if utf16 {
        String::from_utf16(&bytes.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect::<Vec<_>>()).ok()
    } else {
        String::from_utf8(bytes.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_plan_shows_chat_and_completions() {
        let user: Value = serde_json::from_str(
            r#"{"quota_snapshots": {
                "chat": {"percent_remaining": 92.5, "unlimited": false, "entitlement": 200},
                "completions": {"percent_remaining": 100.0, "unlimited": false, "entitlement": 2000},
                "premium_interactions": {"percent_remaining": 0.0, "unlimited": false, "entitlement": 0}},
                "quota_reset_date": "2026-10-01", "quota_reset_date_utc": "2026-10-01T00:00:00.000Z"}"#,
        )
        .unwrap();
        let w = windows(&user);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].label, "Mois, chat");
        assert_eq!(w[0].percent, 7.5);
        assert_eq!(w[1].percent, 0.0);
        assert_eq!(w[0].resets_at, parse_iso8601("2026-10-01T00:00:00Z"));
    }

    #[test]
    fn paid_plan_shows_premium_requests_alone() {
        let user: Value = serde_json::from_str(
            r#"{"quota_snapshots": {
                "chat": {"percent_remaining": 100.0, "unlimited": true},
                "premium_interactions": {"percent_remaining": 40.0, "unlimited": false, "entitlement": 300}},
                "quota_reset_date": "2026-10-01"}"#,
        )
        .unwrap();
        let w = windows(&user);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].label, "Mois, premium");
        assert_eq!(w[0].percent, 60.0);
        assert!(w[0].resets_at.is_some());
    }

    #[test]
    fn older_free_plan_shape_is_understood() {
        let user: Value = serde_json::from_str(
            r#"{"monthly_quotas": {"chat": 50, "completions": 2000},
                "limited_user_quotas": {"chat": 40, "completions": 1500}, "limited_user_reset_date": "2026-10-12"}"#,
        )
        .unwrap();
        let w = windows(&user);
        assert!((w[0].percent - 20.0).abs() < 1e-9 && (w[1].percent - 25.0).abs() < 1e-9);
    }

    #[test]
    fn reads_the_signed_in_user_from_the_cli_config() {
        let config = "// managed automatically\n{\"copilot_tokens\": {\"https://github.com:other\": \"ghu_other\", \
            \"https://github.com:me\": \"ghu_mine\"}, \"last_logged_in_user\": {\"login\": \"me\"}}";
        assert_eq!(config_token(config).as_deref(), Some("ghu_mine"));
        assert_eq!(config_token("{}"), None);
    }

    #[test]
    fn reads_the_github_host_of_the_gh_cli() {
        let hosts = "ghe.example.com:\n    oauth_token: gho_enterprise\ngithub.com:\n    oauth_token: gho_public\n";
        assert_eq!(hosts_token(hosts).as_deref(), Some("gho_public"));
        assert_eq!(hosts_token("github.com:\n    user: me\n"), None);
    }

    #[test]
    fn rejects_tokens_that_would_split_a_header() {
        assert!(valid_token("gho_abc\r\nX: y").is_none());
        let utf16: Vec<u8> = "gho_abc".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode_blob(&utf16).as_deref(), Some("gho_abc"));
    }

    /// A real request with this PC's sign-in; prints labels, shares and reset times, never a token.
    #[test]
    #[ignore]
    fn live() {
        match poll() {
            Poll::Read(windows) => {
                for w in windows {
                    println!("{}: {:.1} %, reset {:?}", w.label, w.percent, w.resets_at);
                }
            }
            Poll::Absent => println!("Absent"),
            Poll::Failed(message, wait) => println!("Failed: {message} (wait {wait:?})"),
        }
    }
}

#[cfg(test)]
mod hosts_tests {
    use super::*;

    #[test]
    fn reads_the_github_host_user_not_the_listed_ones() {
        let hosts = "github.com:\n    users:\n        other:\n            oauth_token: x\n    git_protocol: https\n    user: me-2\nexample.com:\n    user: nope\n";
        assert_eq!(hosts_user(hosts).as_deref(), Some("me-2"));
        assert_eq!(hosts_user("github.com:\n    user: \"bad name\"\n"), None);
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    /// Reads the GitHub CLI's folder as a profile would: prints only a summary.
    #[test]
    #[ignore]
    fn live_in() {
        let dir = PathBuf::from(std::env::var("APPDATA").unwrap()).join("GitHub CLI");
        match poll_in(&dir) {
            Poll::Read(w) => w.iter().for_each(|w| println!("{} : {:.1} %", w.label, w.percent)),
            Poll::Absent => println!("Absent"),
            Poll::Failed(m, _) => println!("Échec : {m}"),
        }
    }
}
