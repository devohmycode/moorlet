//! How much of their plan limits Claude Code and Codex have used, for the menu bar.
//!
//! Only reads what those tools already stored on this PC; their sign-ins are never renewed,
//! written or sent anywhere but to their own service:
//! - Claude Code: `api.anthropic.com/api/oauth/usage` with the token in `~/.claude/.credentials.json`
//!   (renewed by Claude Code itself; an expired one is left alone).
//! - Codex: `chatgpt.com/backend-api/wham/usage` with `~/.codex/auth.json`; without an answer, the
//!   last limits Codex wrote into its session files under `~/.codex/sessions`.
//!
//! Every program that reads these limits with the same sign-in shares one allowance, and the
//! service refuses (429) the extra requests. So Moorlet asks as little as it can:
//! - the last reading is kept on disk (`%APPDATA%\moorlet\ai-usage.json`), so a restart shows it at
//!   once and asks again only when it has aged;
//! - a refusal is waited out as long as the service asks, and the last good reading stays shown.
//!
//! The other services (Antigravity, OpenCode, Cursor, Grok, Droid, Copilot, Amp, Warp) are read
//! by `crate::providers`, on a thread of their own so a slow one never holds Claude Code and Codex
//! up.
//!
//! Moorlet reads every service itself: it takes nothing from other programs' readings.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

const CLAUDE_EVERY: u64 = 10 * 60 * 1000;
const CODEX_EVERY: u64 = 5 * 60 * 1000;
/// The wait after a refusal that gives no time of its own, doubled up to `MAX_WAIT` on each refusal.
const FIRST_WAIT: u64 = 10 * 60 * 1000;
const MAX_WAIT: u64 = 60 * 60 * 1000;

/// One limit window: what it is, how much is used, when it starts again (Unix milliseconds).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Window {
    pub label: String,
    pub percent: f64,
    pub resets_at: Option<u64>,
}

/// One tool's reading: its plan, its windows (the session window first), and why the last try failed.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Reading {
    pub plan: Option<String>,
    pub windows: Vec<Window>,
    /// When `windows` were read (Unix milliseconds); 0 before any reading.
    pub updated: u64,
    pub error: Option<String>,
    /// The program that read it when not Moorlet itself: only in readings saved by an older
    /// Moorlet, which took Trayglow's; those are dropped at start.
    pub source: Option<String>,
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// None when the tool is not signed in on this PC.
    pub claude: Option<Reading>,
    pub codex: Option<Reading>,
    /// The other services signed in on this PC, in `OTHERS`' order.
    pub others: Vec<Other>,
}

/// Another service's reading.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Other {
    /// Its key, such as "cursor" (the same as Trayglow's).
    pub key: String,
    pub reading: Reading,
}

/// The other services: their key, their name and their mark.
pub const OTHERS: [(&str, &str, char); 9] = [
    ("antigravity", "Antigravity", crate::brands::ANTIGRAVITY),
    ("antigravity_claude", "Antigravity Claude", crate::brands::ANTIGRAVITY_CLAUDE),
    ("opencode", "OpenCode", crate::brands::OPENCODE),
    ("cursor", "Cursor", crate::brands::CURSOR),
    ("grok", "Grok", crate::brands::GROK),
    ("droid", "Droid", crate::brands::DROID),
    ("copilot", "Copilot", crate::brands::COPILOT),
    ("amp", "Amp", crate::brands::AMP),
    ("warp", "Warp", crate::brands::WARP),
];

/// A service's name and mark, by its key.
pub fn describe(key: &str) -> (String, char) {
    if let Some(p) = profile(key) {
        return (p.name, p.mark);
    }
    match key {
        "claude" => ("Claude Code".into(), crate::brands::CLAUDE),
        "codex" => ("Codex".into(), crate::brands::CODEX),
        _ => OTHERS.iter().find(|o| o.0 == key).map(|o| (o.1.to_string(), o.2)).unwrap_or(("?".into(), '?')),
    }
}

/// A second (third…) account of a service, read from a folder of its own, as the service's tool
/// does when its folder variable (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `GROK_HOME`) points there.
#[derive(Clone, Debug)]
pub struct Profile {
    /// "claude#2": the service's key, '#', a number of its own.
    pub key: String,
    /// The service's key: "claude", "codex" or "grok".
    pub service: String,
    /// The name shown, such as "Claude Code · Travail".
    pub name: String,
    pub mark: char,
    pub dir: PathBuf,
}

/// The services that can have profiles, with the files their sign-in can be kept in, in their
/// folder (any one is enough).
pub const PROFILE_SERVICES: [(&str, &[&str]); 6] = [
    ("claude", &[".credentials.json"]),
    ("codex", &["auth.json"]),
    ("grok", &["auth.json"]),
    ("copilot", &["config.json", "hosts.yml"]),
    ("cursor", &["User\\globalStorage\\state.vscdb"]),
    ("droid", &["auth.v2.keyring", "auth.v2.file", "auth.json", ".factory\\auth.v2.keyring", ".factory\\auth.v2.file", ".factory\\auth.json"]),
];

static PROFILES: Mutex<Vec<Profile>> = Mutex::new(Vec::new());

/// Sets the profiles to read and show.
pub fn set_profiles(profiles: Vec<Profile>) {
    if let Ok(mut p) = PROFILES.lock() {
        *p = profiles;
    }
    if let Ok(mut usage) = latest().lock() {
        let keys: Vec<String> = PROFILES.lock().map(|p| p.iter().map(|p| p.key.clone()).collect()).unwrap_or_default();
        usage.others.retain(|o| !o.key.contains('#') || keys.contains(&o.key));
    }
    REFRESH_OTHERS.store(true, Ordering::Relaxed);
}

fn profile(key: &str) -> Option<Profile> {
    PROFILES.lock().ok()?.iter().find(|p| p.key == key).cloned()
}

/// Reads a profile: its service's reader, in its folder.
fn poll_profile(p: &Profile) -> Outcome {
    match p.service.as_str() {
        "claude" => fetch_claude_in(&p.dir),
        "codex" => fetch_codex_in(&p.dir),
        "grok" => outcome(crate::providers::grok::poll_in(&p.dir)),
        "copilot" => outcome(crate::providers::copilot::poll_in(&p.dir)),
        "cursor" => outcome(crate::providers::cursor::poll_in(&p.dir)),
        "droid" => outcome(crate::providers::droid::poll_in(&p.dir)),
        _ => Outcome::Absent,
    }
}

/// A reader's answer as a reading taken now.
fn outcome(poll: crate::providers::Poll) -> Outcome {
    match poll {
        crate::providers::Poll::Read(windows) => Outcome::Read(Reading { windows, updated: now_ms(), ..Default::default() }),
        crate::providers::Poll::Absent => Outcome::Absent,
        crate::providers::Poll::Failed(error, wait) => Outcome::Failed(error, wait),
    }
}

/// The order the user chose, by key; the others come after, in their usual order.
static ORDER: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn set_order(order: Vec<String>) {
    if let Ok(mut o) = ORDER.lock() {
        *o = order;
    }
}

/// The readings to show, in the order chosen: key, name, mark and reading.
pub fn ordered(usage: &Usage) -> Vec<(String, String, char, Reading)> {
    let mut all: Vec<(String, Reading)> = Vec::new();
    if let Some(r) = &usage.claude {
        all.push(("claude".into(), r.clone()));
    }
    if let Some(r) = &usage.codex {
        all.push(("codex".into(), r.clone()));
    }
    all.extend(usage.others.iter().map(|o| (o.key.clone(), o.reading.clone())));
    let order = ORDER.lock().map(|o| o.clone()).unwrap_or_default();
    let rank = |key: &str| order.iter().position(|k| k == key).unwrap_or(usize::MAX);
    // Stable: those not ranked keep their usual order.
    all.sort_by_key(|(key, _)| rank(key));
    all.into_iter()
        .map(|(key, reading)| {
            let (name, mark) = describe(&key);
            (key, name, mark, reading)
        })
        .collect()
}

static LATEST: OnceLock<Mutex<Usage>> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(true);
static REFRESH: AtomicBool = AtomicBool::new(false);

fn latest() -> &'static Mutex<Usage> {
    LATEST.get_or_init(|| Mutex::new(Usage::default()))
}

/// The last readings; empty while turned off.
pub fn current() -> Usage {
    if !ENABLED.load(Ordering::Relaxed) {
        return Usage::default();
    }
    let mut usage = latest().lock().map(|u| u.clone()).unwrap_or_default();
    if !shown("claude") {
        usage.claude = None;
    }
    if !shown("codex") {
        usage.codex = None;
    }
    usage.others.retain(|o| shown(&o.key));
    usage
}

/// The services the user hides, by key ("claude", "codex", or one of `OTHERS`).
static HIDDEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Sets the services the user hides: they are neither shown nor asked.
pub fn set_hidden(keys: Vec<String>) {
    if let Ok(mut hidden) = HIDDEN.lock() {
        *hidden = keys;
    }
    // Those shown again are read at once.
    REFRESH.store(true, Ordering::Relaxed);
    REFRESH_OTHERS.store(true, Ordering::Relaxed);
}

/// Whether the service with key `key` is shown (and read).
pub fn shown(key: &str) -> bool {
    HIDDEN.lock().map(|h| !h.iter().any(|k| k == key)).unwrap_or(true)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
    if on {
        REFRESH.store(true, Ordering::Relaxed);
        REFRESH_OTHERS.store(true, Ordering::Relaxed);
    }
}

/// Asks again now (the menu's "Refresh"), except where a refusal still asks to wait.
pub fn refresh() {
    REFRESH.store(true, Ordering::Relaxed);
    REFRESH_OTHERS.store(true, Ordering::Relaxed);
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// When each tool may next be asked, and how long the last refusal made it wait.
struct Schedule {
    next: u64,
    wait: u64,
}

/// What is kept on disk between runs: the readings, and when each service was last asked.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    usage: Usage,
    claude_asked: u64,
    codex_asked: u64,
    /// The other services, by key.
    others_asked: std::collections::HashMap<String, u64>,
}

/// When each service was last asked, for `Saved`: both readers' threads keep it here.
static ASKED: Mutex<(u64, u64, Option<std::collections::HashMap<String, u64>>)> = Mutex::new((0, 0, None));

/// Saves the readings and when each service was last asked.
fn persist() {
    let Ok(usage) = latest().lock().map(|u| u.clone()) else { return };
    let Ok(asked) = ASKED.lock() else { return };
    save(&Saved { usage, claude_asked: asked.0, codex_asked: asked.1, others_asked: asked.2.clone().unwrap_or_default() });
}

fn saved_file() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("moorlet").join("ai-usage.json")
}

fn load_saved() -> Saved {
    std::fs::read_to_string(saved_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Writes the readings next to the file, then puts them in its place: a crash never leaves half a file.
fn save(saved: &Saved) {
    let path = saved_file();
    let Some(dir) = path.parent() else { return };
    let _ = std::fs::create_dir_all(dir);
    let Ok(text) = serde_json::to_string_pretty(saved) else { return };
    let temporary = dir.join("ai-usage.json.tmp");
    if std::fs::write(&temporary, text).is_ok() {
        let _ = std::fs::rename(&temporary, &path);
    }
}

/// Starts the background readers (once).
pub fn start() {
    let mut saved = load_saved();
    // Readings an older Moorlet took from Trayglow go: their services are read again at once.
    if saved.usage.claude.as_ref().is_some_and(|r| r.source.is_some()) {
        saved.usage.claude = None;
        saved.claude_asked = 0;
    }
    if saved.usage.codex.as_ref().is_some_and(|r| r.source.is_some()) {
        saved.usage.codex = None;
        saved.codex_asked = 0;
    }
    for other in saved.usage.others.iter().filter(|o| o.reading.source.is_some()) {
        saved.others_asked.remove(&other.key);
    }
    saved.usage.others.retain(|o| o.reading.source.is_none());
    start_others(&saved);
    if let Ok(mut usage) = latest().lock() {
        *usage = saved.usage.clone();
    }
    std::thread::spawn(move || {
        // After a restart, a service is asked again only once its reading has aged.
        let mut claude = Schedule { next: saved.claude_asked + CLAUDE_EVERY, wait: FIRST_WAIT };
        let mut codex = Schedule { next: saved.codex_asked + CODEX_EVERY, wait: FIRST_WAIT };
        if let Ok(mut a) = ASKED.lock() {
            *a = (saved.claude_asked, saved.codex_asked, Some(saved.others_asked.clone()));
        }
        loop {
            let forced = REFRESH.swap(false, Ordering::Relaxed);
            if ENABLED.load(Ordering::Relaxed) {
                let now = now_ms();
                let mut changed = false;
                // A reading younger than the interval puts the request off; a refresh skips the
                // regular wait, but never a refusal's.
                let age = |pick: fn(&Usage) -> &Option<Reading>| current_reading(pick).map_or(0, |r| r.updated);
                claude.next = claude.next.max(age(|u| &u.claude) + CLAUDE_EVERY);
                codex.next = codex.next.max(age(|u| &u.codex) + CODEX_EVERY);
                if shown("claude") && (now >= claude.next || forced && claude.wait == FIRST_WAIT && age(|u| &u.claude) + 60_000 < now) {
                    let result = fetch_claude();
                    claude.next = now + schedule_after(&result, &mut claude.wait, CLAUDE_EVERY);
                    if let Ok(mut a) = ASKED.lock() {
                        a.0 = now;
                    }
                    store(|u| &mut u.claude, result);
                    changed = true;
                }
                if shown("codex") && (now >= codex.next || forced && codex.wait == FIRST_WAIT && age(|u| &u.codex) + 60_000 < now) {
                    let result = fetch_codex();
                    codex.next = now + schedule_after(&result, &mut codex.wait, CODEX_EVERY);
                    if let Ok(mut a) = ASKED.lock() {
                        a.1 = now;
                    }
                    store(|u| &mut u.codex, result);
                    changed = true;
                }
                if changed {
                    persist();
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// The other services' reader: each asked every `providers::EVERY`, or as long as a refusal asks.
fn start_others(saved: &Saved) {
    let asked = saved.others_asked.clone();
    std::thread::spawn(move || {
        let mut schedules: std::collections::HashMap<String, Schedule> = std::collections::HashMap::new();
        let mut forced = false;
        loop {
            forced |= REFRESH_OTHERS.swap(false, Ordering::Relaxed);
            if ENABLED.load(Ordering::Relaxed) {
                // The services, then the profiles as they now are.
                let profiles = PROFILES.lock().map(|p| p.clone()).unwrap_or_default();
                let keys: Vec<String> = OTHERS.iter().map(|o| o.0.to_string()).chain(profiles.iter().map(|p| p.key.clone())).collect();
                for key in &keys {
                    let key = key.as_str();
                    let schedule = schedules
                        .entry(key.to_string())
                        .or_insert_with(|| Schedule { next: asked.get(key).copied().unwrap_or(0) + crate::providers::EVERY, wait: FIRST_WAIT });
                    if !shown(key) {
                        continue;
                    }
                    let now = now_ms();
                    let age = other_reading(key).map_or(0, |r| r.updated);
                    schedule.next = schedule.next.max(age + crate::providers::EVERY);
                    if now < schedule.next && !(forced && schedule.wait == FIRST_WAIT && age + 60_000 < now) {
                        continue;
                    }
                    let result = match profiles.iter().find(|p| p.key == key) {
                        Some(p) => poll_profile(p),
                        None => match crate::providers::poll(key) {
                            crate::providers::Poll::Read(windows) => Outcome::Read(Reading { windows, updated: now_ms(), ..Default::default() }),
                            crate::providers::Poll::Absent => Outcome::Absent,
                            crate::providers::Poll::Failed(error, wait) => Outcome::Failed(error, wait),
                        },
                    };
                    schedule.next = now + schedule_after(&result, &mut schedule.wait, crate::providers::EVERY);
                    if let Ok(mut a) = ASKED.lock() {
                        a.2.get_or_insert_with(Default::default).insert(key.to_string(), now);
                    }
                    store_other(key, result);
                    persist();
                }
                forced = false;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

static REFRESH_OTHERS: AtomicBool = AtomicBool::new(false);

fn other_reading(key: &str) -> Option<Reading> {
    latest().lock().ok().and_then(|u| u.others.iter().find(|o| o.key == key).map(|o| o.reading.clone()))
}

/// Keeps another service's new reading, or its last good windows with the error that followed.
fn store_other(key: &str, result: Outcome) {
    let Ok(mut usage) = latest().lock() else { return };
    let found = usage.others.iter().position(|o| o.key == key);
    match (result, found) {
        (Outcome::Read(r), Some(i)) => usage.others[i].reading = r,
        (Outcome::Read(r), None) => usage.others.push(Other { key: key.to_string(), reading: r }),
        (Outcome::Absent, Some(i)) => {
            usage.others.remove(i);
        }
        (Outcome::Absent, None) => {}
        (Outcome::Failed(error, _), Some(i)) => usage.others[i].reading.error = Some(error),
        // A service that has never been read is not shown just to say it failed.
        (Outcome::Failed(..), None) => {}
    }
    sort_others(&mut usage.others);
}

/// In `OTHERS`' order.
fn sort_others(others: &mut [Other]) {
    others.sort_by_key(|o| OTHERS.iter().position(|(key, ..)| *key == o.key).unwrap_or(usize::MAX));
}

fn current_reading(pick: fn(&Usage) -> &Option<Reading>) -> Option<Reading> {
    latest().lock().ok().and_then(|u| pick(&u).clone())
}

/// What a try gave: a reading, the tool not signed in, or a failure (with a wait asked by the service).
enum Outcome {
    Read(Reading),
    Absent,
    Failed(String, Option<u64>),
}

fn schedule_after(result: &Outcome, wait: &mut u64, every: u64) -> u64 {
    match result {
        Outcome::Failed(_, Some(asked)) => {
            let ms = (*asked * 1000).max(*wait);
            *wait = (*wait * 2).min(MAX_WAIT);
            ms
        }
        Outcome::Failed(..) => every,
        _ => {
            *wait = FIRST_WAIT;
            every
        }
    }
}

/// Keeps a new reading, or the last good windows with the error that followed them.
fn store(slot: impl Fn(&mut Usage) -> &mut Option<Reading>, result: Outcome) {
    let Ok(mut usage) = latest().lock() else { return };
    let slot = slot(&mut usage);
    match result {
        Outcome::Read(r) => *slot = Some(r),
        Outcome::Absent => *slot = None,
        Outcome::Failed(error, _) => {
            let reading = slot.get_or_insert_with(Reading::default);
            reading.error = Some(error);
        }
    }
}

fn home() -> PathBuf {
    std::env::var("USERPROFILE").map(PathBuf::from).unwrap_or_default()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn failure(response: &crate::http::Response) -> Outcome {
    match response.status {
        401 | 403 => Outcome::Failed("connexion refusée : reconnectez l'outil".into(), None),
        429 => Outcome::Failed("trop de demandes : nouvel essai plus tard".into(), Some(response.retry_after.unwrap_or(0))),
        s => Outcome::Failed(format!("le service a répondu {s}"), None),
    }
}

// ---------- Claude Code ----------

fn fetch_claude() -> Outcome {
    fetch_claude_in(&home().join(".claude"))
}

/// Claude Code's sign-in kept in `dir` (its usual folder, or a profile's).
fn fetch_claude_in(dir: &Path) -> Outcome {
    let Some(creds) = read_json(&dir.join(".credentials.json")) else { return Outcome::Absent };
    let oauth = &creds["claudeAiOauth"];
    let Some(token) = oauth["accessToken"].as_str() else { return Outcome::Absent };
    let plan = oauth["subscriptionType"].as_str().map(capitalize);
    // Only Claude Code renews its sign-in: renewing it here would sign Claude Code out.
    if oauth["expiresAt"].as_u64().is_some_and(|exp| exp < now_ms()) {
        return Outcome::Failed("connexion expirée : elle se renouvelle au prochain usage de Claude Code".into(), None);
    }
    let bearer = format!("Bearer {token}");
    let headers = [("Authorization", bearer.as_str()), ("anthropic-beta", "oauth-2025-04-20")];
    let response = match crate::http::request("api.anthropic.com", "/api/oauth/usage", "Moorlet/0.1", &headers) {
        Ok(r) => r,
        Err(_) => return Outcome::Failed("hors ligne".into(), None),
    };
    if response.status != 200 {
        return failure(&response);
    }
    let Ok(body) = serde_json::from_str::<Value>(&response.body) else { return Outcome::Failed("réponse illisible".into(), None) };
    let windows: Vec<Window> = [
        ("five_hour", "Session (5 h)"),
        ("seven_day", "Semaine"),
        ("seven_day_opus", "Semaine, Opus"),
        ("seven_day_sonnet", "Semaine, Sonnet"),
    ]
    .iter()
    .filter_map(|(field, label)| {
        let w = body.get(*field)?;
        Some(Window {
            label: label.to_string(),
            percent: w.get("utilization")?.as_f64()?,
            resets_at: w.get("resets_at").and_then(Value::as_str).and_then(parse_iso_ms),
        })
    })
    .collect();
    if windows.is_empty() {
        return Outcome::Failed("réponse sans limites".into(), None);
    }
    Outcome::Read(Reading { plan, windows, updated: now_ms(), error: None, source: None })
}

// ---------- Codex ----------

fn fetch_codex() -> Outcome {
    fetch_codex_in(&home().join(".codex"))
}

/// Codex's sign-in and sessions kept in `dir` (its usual folder, or a profile's).
fn fetch_codex_in(dir: &Path) -> Outcome {
    let dir = dir.to_path_buf();
    let Some(auth) = read_json(&dir.join("auth.json")) else {
        return codex_from_sessions(&dir).map_or(Outcome::Absent, Outcome::Read);
    };
    match codex_live(&auth) {
        Outcome::Failed(error, wait) => match codex_from_sessions(&dir) {
            // The last limits Codex wrote, with why they are not live.
            Some(r) if wait.is_none() => Outcome::Read(Reading { error: Some(error), ..r }),
            _ => Outcome::Failed(error, wait),
        },
        other => other,
    }
}

fn codex_live(auth: &Value) -> Outcome {
    let tokens = &auth["tokens"];
    let Some(token) = tokens["access_token"].as_str() else { return Outcome::Failed("pas de connexion ChatGPT".into(), None) };
    let bearer = format!("Bearer {token}");
    let mut headers = vec![("Authorization", bearer.as_str())];
    if let Some(account) = tokens["account_id"].as_str() {
        headers.push(("chatgpt-account-id", account));
    }
    let response = match crate::http::request("chatgpt.com", "/backend-api/wham/usage", "codex_cli_rs", &headers) {
        Ok(r) => r,
        Err(_) => return Outcome::Failed("hors ligne".into(), None),
    };
    if response.status != 200 {
        return failure(&response);
    }
    let Ok(body) = serde_json::from_str::<Value>(&response.body) else { return Outcome::Failed("réponse illisible".into(), None) };
    let limits = &body["rate_limit"];
    let windows: Vec<Window> = ["primary_window", "secondary_window"]
        .iter()
        .filter_map(|k| {
            let w = &limits[*k];
            let percent = w["used_percent"].as_f64()?;
            let minutes = w["limit_window_seconds"].as_u64().unwrap_or(0) / 60;
            let resets_at =
                w["reset_at"].as_u64().map(|s| s * 1000).or_else(|| w["reset_after_seconds"].as_u64().map(|s| now_ms() + s * 1000));
            Some(Window { label: window_label(minutes), percent, resets_at })
        })
        .collect();
    if windows.is_empty() {
        return Outcome::Failed("réponse sans limites".into(), None);
    }
    Outcome::Read(Reading { plan: body["plan_type"].as_str().map(capitalize), windows, updated: now_ms(), error: None, source: None })
}

fn window_label(minutes: u64) -> String {
    match minutes {
        0..=360 => format!("Session ({} h)", (minutes / 60).max(1)),
        361..=1440 => "Jour".into(),
        1441..=11_520 => "Semaine".into(),
        _ => "Mois".into(),
    }
}

/// Codex writes its limits with every turn, near the end of a session file that can grow large.
const SESSION_TAIL: u64 = 2 * 1024 * 1024;

fn codex_from_sessions(dir: &Path) -> Option<Reading> {
    let mut files = Vec::new();
    collect_jsonl(&dir.join("sessions"), &mut files, 0);
    // Newest first by name, which holds the start time (Codex rewrites old files when resuming).
    files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    for file in files.into_iter().take(15) {
        let Some(text) = read_tail(&file, SESSION_TAIL) else { continue };
        for line in text.lines().rev() {
            if !line.contains("\"rate_limits\":{") {
                continue;
            }
            let Ok(event) = serde_json::from_str::<Value>(line) else { continue };
            let limits = &event["payload"]["rate_limits"];
            let windows: Vec<Window> = ["primary", "secondary"]
                .iter()
                .filter_map(|k| {
                    let w = &limits[*k];
                    let minutes = w.get("window_minutes")?.as_u64()?;
                    let resets_at = w.get("resets_at").and_then(Value::as_u64).map(|s| s * 1000);
                    // A window that has ended since starts again from nothing.
                    let percent = if resets_at.is_some_and(|r| r < now_ms()) { 0.0 } else { w.get("used_percent")?.as_f64()? };
                    Some(Window { label: window_label(minutes), percent, resets_at })
                })
                .collect();
            if windows.is_empty() {
                continue;
            }
            let plan = event["payload"]["plan_type"].as_str().or(limits["plan_type"].as_str()).map(capitalize);
            let updated = event["timestamp"].as_str().and_then(parse_iso_ms).unwrap_or_else(now_ms);
            return Some(Reading { plan, windows, updated, error: None, source: None });
        }
    }
    None
}

fn collect_jsonl(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && depth < 4 {
            collect_jsonl(&path, out, depth + 1);
        } else if path.extension().is_some_and(|e| e == "jsonl") {
            out.push(path);
        }
    }
}

/// The last `max` bytes of a file as text, from its first whole line.
fn read_tail(path: &Path, max: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(max);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(if start == 0 { text.into_owned() } else { text.split_once('\n').map_or("", |(_, rest)| rest).to_string() })
}

/// `2026-12-15T16:00:00.123456+00:00` (or with `Z`) in Unix milliseconds.
fn parse_iso_ms(s: &str) -> Option<u64> {
    let num = |range: std::ops::Range<usize>| s.get(range)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    // Days from 1970-01-01 to the date (Howard Hinnant's days_from_civil).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut secs = days * 86_400 + h * 3600 + mi * 60 + sec;
    // The offset after the seconds and any fraction: +hh:mm or -hh:mm; Z or none is UTC.
    let rest = &s[19..];
    if let Some(at) = rest.find(['+', '-']) {
        let sign = if rest.as_bytes()[at] == b'+' { 1 } else { -1 };
        let oh: i64 = rest.get(at + 1..at + 3)?.parse().ok()?;
        let om: i64 = rest.get(at + 4..at + 6).and_then(|m| m.parse().ok()).unwrap_or(0);
        secs -= sign * (oh * 3600 + om * 60);
    }
    u64::try_from(secs * 1000).ok()
}

/// "dans 2 h 14 min", "dans 3 j 5 h": the time left until `at`.
pub fn time_until(at: u64) -> String {
    let minutes = at.saturating_sub(now_ms()) / 60_000;
    match minutes {
        0 => "dans moins d'une minute".into(),
        1..=59 => format!("dans {minutes} min"),
        60..=1439 => format!("dans {} h {:02} min", minutes / 60, minutes % 60),
        _ => format!("dans {} j {} h", minutes / 1440, minutes % 1440 / 60),
    }
}
