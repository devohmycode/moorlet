//! Online accounts: Google (Calendar, and Gmail's headers for the mail) and Microsoft (Outlook's
//! calendar), read only. Moorlet has no OAuth client of its own: the user creates one (a Google
//! « Desktop app », a Microsoft « Mobile and desktop » registration with `http://localhost` as
//! redirect) and gives its identifier, and for Google its secret, in the panel.
//!
//! Signing in follows the desktop flow with PKCE: the browser opens the provider's page, which
//! sends the code back to a one-time listener on `127.0.0.1`. The tokens are kept encrypted for
//! this Windows account (DPAPI) in `%APPDATA%\moorlet\account-*.bin`; the access token lives in
//! memory only. Every five minutes the connected accounts' next appointments (seven days) and,
//! for Google, the unread mail are read again.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::calendar::Event;
use crate::panel::{self, Row};
use crate::secure;
use crate::tools;
use windows::Win32::Foundation::HWND;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Provider {
    Google,
    Microsoft,
}

pub const PROVIDERS: [Provider; 2] = [Provider::Google, Provider::Microsoft];

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::Google => "Google",
            Provider::Microsoft => "Microsoft",
        }
    }
    fn file(self) -> &'static str {
        match self {
            Provider::Google => "account-google.bin",
            Provider::Microsoft => "account-microsoft.bin",
        }
    }
    fn index(self) -> usize {
        PROVIDERS.iter().position(|p| *p == self).unwrap_or(0)
    }
    fn scopes(self) -> &'static str {
        match self {
            Provider::Google => "https://www.googleapis.com/auth/calendar.readonly https://www.googleapis.com/auth/gmail.metadata",
            Provider::Microsoft => "offline_access Calendars.ReadBasic User.Read",
        }
    }
    fn token_host(self) -> (&'static str, &'static str) {
        match self {
            Provider::Google => ("oauth2.googleapis.com", "/token"),
            Provider::Microsoft => ("login.microsoftonline.com", "/common/oauth2/v2.0/token"),
        }
    }
    /// Whether its client needs a secret (Google's desktop clients do; Microsoft's public ones do not).
    fn needs_secret(self) -> bool {
        self == Provider::Google
    }
}

/// What is kept, encrypted, for an account.
#[derive(Clone, Serialize, Deserialize, Default, Debug)]
pub struct Account {
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub refresh_token: String,
}

pub fn load(p: Provider) -> Account {
    std::fs::read(tools::data_dir().join(p.file()))
        .ok()
        .and_then(|sealed| secure::unprotect(&sealed))
        .and_then(|plain| serde_json::from_slice(&plain).ok())
        .unwrap_or_default()
}

fn store(p: Provider, account: &Account) {
    let path = tools::data_dir().join(p.file());
    if account.client_id.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    if let Ok(plain) = serde_json::to_vec(account)
        && let Some(sealed) = secure::protect(&plain)
    {
        let _ = std::fs::write(path, sealed);
    }
}

pub fn connected(p: Provider) -> bool {
    !load(p).refresh_token.is_empty()
}

/// Access tokens in memory: provider, token, until when.
static ACCESS: Mutex<Vec<(usize, String, Instant)>> = Mutex::new(Vec::new());
/// Where each provider's sign-in stands, for the panel.
static STATUS: Mutex<[String; 2]> = Mutex::new([String::new(), String::new()]);

fn set_status(p: Provider, text: &str) {
    if let Ok(mut s) = STATUS.lock() {
        s[p.index()] = text.to_string();
    }
}

fn status(p: Provider) -> String {
    STATUS.lock().map(|s| s[p.index()].clone()).unwrap_or_default()
}

/// A form body.
fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", secure::encode(v))).collect::<Vec<_>>().join("&")
}

/// Posts `body` to the provider's token endpoint; the JSON answer.
fn token_request(p: Provider, body: &str) -> Result<Value, String> {
    let (host, path) = p.token_host();
    let r = crate::http::send("POST", host, path, "Moorlet/0.1", &[("Content-Type", "application/x-www-form-urlencoded")], Some(body.as_bytes())).map_err(|e| e.message())?;
    let json: Value = serde_json::from_str(&r.body).map_err(|e| e.to_string())?;
    if r.status != 200 {
        let why = json.get("error_description").or_else(|| json.get("error")).and_then(Value::as_str).unwrap_or("refusé");
        return Err(format!("HTTP {} : {why}", r.status));
    }
    Ok(json)
}

fn remember(p: Provider, json: &Value) -> Option<String> {
    let token = json.get("access_token")?.as_str()?.to_string();
    let life = json.get("expires_in").and_then(Value::as_u64).unwrap_or(3600);
    if let Ok(mut a) = ACCESS.lock() {
        a.retain(|(i, _, _)| *i != p.index());
        a.push((p.index(), token.clone(), Instant::now() + Duration::from_secs(life.saturating_sub(60))));
    }
    Some(token)
}

/// A valid access token for `p`, renewed with the refresh token when needed.
pub fn access(p: Provider) -> Result<String, String> {
    if let Ok(a) = ACCESS.lock()
        && let Some((_, token, until)) = a.iter().find(|(i, _, _)| *i == p.index())
        && Instant::now() < *until
    {
        return Ok(token.clone());
    }
    let mut account = load(p);
    if account.refresh_token.is_empty() {
        return Err("Compte non connecté".to_string());
    }
    let json = token_request(
        p,
        &form(&[
            ("client_id", &account.client_id),
            ("client_secret", &account.client_secret),
            ("refresh_token", &account.refresh_token),
            ("grant_type", "refresh_token"),
            ("scope", if p == Provider::Microsoft { p.scopes() } else { "" }),
        ]),
    )?;
    // Microsoft may send a new refresh token: keep it.
    if let Some(r) = json.get("refresh_token").and_then(Value::as_str) {
        account.refresh_token = r.to_string();
        store(p, &account);
    }
    remember(p, &json).ok_or_else(|| "Réponse sans jeton".to_string())
}

/// Signs in to `p` in the browser, in the background.
fn sign_in(p: Provider) {
    set_status(p, "Ouverture du navigateur…");
    std::thread::spawn(move || {
        let result = flow(p);
        set_status(p, &match result {
            Ok(()) => "Connecté".to_string(),
            Err(e) => format!("Échec : {e}"),
        });
        if connected(p) {
            sync_one(p);
        }
    });
}

fn flow(p: Provider) -> Result<(), String> {
    let mut account = load(p);
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = match p {
        Provider::Google => format!("http://127.0.0.1:{port}"),
        Provider::Microsoft => format!("http://localhost:{port}"),
    };
    let verifier = secure::base64url(&secure::random(32));
    let challenge = secure::base64url(&secure::sha256(verifier.as_bytes()));
    let state = secure::base64url(&secure::random(16));
    let query = form(&[
        ("client_id", &account.client_id),
        ("redirect_uri", &redirect),
        ("response_type", "code"),
        ("scope", p.scopes()),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", &state),
    ]);
    let url = match p {
        Provider::Google => format!("https://accounts.google.com/o/oauth2/v2/auth?{query}&access_type=offline&prompt=consent"),
        Provider::Microsoft => format!("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?{query}&response_mode=query"),
    };
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    crate::launch(&url);
    set_status(p, "Autorisez Moorlet dans le navigateur…");

    // The browser comes back with the code (five minutes at most).
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let until = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if Instant::now() > until {
            return Err("délai dépassé".to_string());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buffer = [0u8; 4096];
                let n = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..n]).to_string();
                let target = request.split_whitespace().nth(1).unwrap_or("").to_string();
                let params = query_params(&target);
                let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
                let page = |text: &str| format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!doctype html><meta charset=utf-8><title>Moorlet</title><p style=\"font:16px system-ui;margin:3em\">{text}</p>");
                if get("state").as_deref() != Some(state.as_str()) {
                    // Another request (a favicon): ignored.
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                if let Some(code) = get("code") {
                    let _ = stream.write_all(page("Moorlet est connecté. Vous pouvez fermer cet onglet.").as_bytes());
                    break code;
                }
                let why = get("error_description").or_else(|| get("error")).unwrap_or_else(|| "refusé".into());
                let _ = stream.write_all(page("La connexion a été refusée.").as_bytes());
                return Err(why);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(150)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let json = token_request(
        p,
        &form(&[
            ("client_id", &account.client_id),
            ("client_secret", &account.client_secret),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("grant_type", "authorization_code"),
            ("code_verifier", &verifier),
        ]),
    )?;
    account.refresh_token = json.get("refresh_token").and_then(Value::as_str).ok_or("pas de jeton de renouvellement")?.to_string();
    store(p, &account);
    remember(p, &json);
    Ok(())
}

/// The name=value pairs of a request target's query, decoded.
fn query_params(target: &str) -> Vec<(String, String)> {
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    query.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (secure::decode(k), secure::decode(v))).collect()
}

/// A GET with the account's token; the JSON answer.
pub fn get(p: Provider, host: &str, path: &str, extra: &[(&str, &str)]) -> Result<Value, String> {
    let token = access(p)?;
    let auth = format!("Bearer {token}");
    let mut headers = vec![("Authorization", auth.as_str())];
    headers.extend_from_slice(extra);
    let r = crate::http::request(host, path, "Moorlet/0.1", &headers).map_err(|e| e.message())?;
    if r.status != 200 {
        return Err(format!("HTTP {}", r.status));
    }
    serde_json::from_str(&r.body).map_err(|e| e.to_string())
}

/// `ms` as UTC RFC 3339 (« 2026-12-18T13:30:00Z »).
pub fn rfc3339(ms: u64) -> String {
    let secs = ms / 1000;
    let (y, m, d) = crate::dates::civil_from_days((secs / 86_400) as i64);
    let s = secs % 86_400;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// Reads an RFC 3339 time (« 2026-12-18T14:30:00+01:00 », « …Z », or without a zone: UTC) or a
/// date alone (local midnight), in Unix milliseconds.
pub fn parse_time(text: &str) -> Option<u64> {
    let (date, time) = match text.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (text, None),
    };
    let (y, mo, d) = crate::dates::parse_iso(date)?;
    let Some(time) = time else {
        return Some(crate::dates::to_ms(crate::dates::Local { year: y, month: mo, day: d, hour: 0, minute: 0 }));
    };
    // The zone: Z, +hh:mm, -hh:mm, or none.
    let (clock, offset) = if let Some(c) = time.strip_suffix('Z') {
        (c, 0i64)
    } else if let Some(i) = time.rfind(['+', '-']).filter(|&i| i >= 5) {
        let (h, m) = time[i + 1..].split_once(':')?;
        let minutes = h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?;
        (&time[..i], if &time[i..=i] == "-" { -minutes } else { minutes })
    } else {
        (time, 0)
    };
    let mut parts = clock.split(':');
    let h: i64 = parts.next()?.parse().ok()?;
    let mi: i64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next().unwrap_or("0").parse().ok()?;
    let days = crate::dates::days_from_civil(y, mo, d);
    let secs = days * 86_400 + h * 3600 + mi * 60 + s as i64 - offset * 60;
    (secs >= 0).then_some(secs as u64 * 1000)
}

/// The next seven days of `p`'s main calendar.
fn calendar(p: Provider) -> Result<Vec<Event>, String> {
    let now = crate::dates::now_ms();
    let (from, to) = (rfc3339(now - 3_600_000), rfc3339(now + 7 * 86_400_000));
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    match p {
        Provider::Google => {
            let path = format!("/calendar/v3/calendars/primary/events?singleEvents=true&orderBy=startTime&maxResults=25&timeMin={}&timeMax={}", secure::encode(&from), secure::encode(&to));
            let json = get(p, "www.googleapis.com", &path, &[])?;
            Ok(json
                .get("items")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|e| {
                            let start = e.get("start")?;
                            let end = e.get("end")?;
                            let all_day = start.get("date").is_some();
                            let pick = |v: &Value| v.get("dateTime").or_else(|| v.get("date")).and_then(Value::as_str).and_then(parse_time);
                            Some(Event { title: text(e, "summary"), place: text(e, "location"), start: pick(start)?, end: pick(end)?, all_day })
                        })
                        .collect()
                })
                .unwrap_or_default())
        }
        Provider::Microsoft => {
            let path = format!(
                "/v1.0/me/calendarView?startDateTime={}&endDateTime={}&$top=25&$orderby=start/dateTime&$select=subject,location,start,end,isAllDay",
                secure::encode(&from),
                secure::encode(&to)
            );
            let json = get(p, "graph.microsoft.com", &path, &[("Prefer", "outlook.timezone=\"UTC\"")])?;
            Ok(json
                .get("value")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|e| {
                            let pick = |k: &str| e.get(k)?.get("dateTime")?.as_str().and_then(parse_time);
                            let place = e.get("location").and_then(|l| l.get("displayName")).and_then(Value::as_str).unwrap_or("").to_string();
                            Some(Event { title: text(e, "subject"), place, start: pick("start")?, end: pick("end")?, all_day: e.get("isAllDay").and_then(Value::as_bool).unwrap_or(false) })
                        })
                        .collect()
                })
                .unwrap_or_default())
        }
    }
}

/// Reads `p`'s calendar (and Google's mail) again.
fn sync_one(p: Provider) {
    match calendar(p) {
        Ok(events) => crate::agenda::set_online(p.name(), events),
        Err(e) => set_status(p, &format!("Lecture impossible : {e}")),
    }
    if p == Provider::Google {
        crate::mail::refresh();
    }
}

/// Starts the periodic reading (call once).
pub fn start() {
    std::thread::spawn(|| {
        loop {
            for p in PROVIDERS {
                if connected(p) {
                    sync_one(p);
                }
            }
            std::thread::sleep(Duration::from_secs(5 * 60));
        }
    });
}

/// The commands of a provider's lines: its index × `PER` plus these.
const PER: usize = 50;
const FIELD: usize = 0;
const SIGN_IN: usize = 1;
const SIGN_OUT: usize = 2;
const FORGET: usize = 3;
const REFRESH: usize = 4;

/// The lines for provider `p`, its commands from `base + p.index() × PER`. A page holds one field
/// at most: pass a single provider for a page that may show another field.
pub fn provider_rows(p: Provider, base: usize) -> Vec<Row> {
    let b = base + p.index() * PER;
    let account = load(p);
    let mut rows = vec![Row::Section(p.name().to_string())];
    let said = status(p);
    if !account.refresh_token.is_empty() {
        rows.push(Row::Note(if said.is_empty() { "Connecté, en lecture seule".to_string() } else { said }));
        rows.push(Row::Action { id: b + REFRESH, glyph: Some('\u{E72C}'), text: "Relire maintenant".to_string() });
        rows.push(Row::Action { id: b + SIGN_OUT, glyph: Some('\u{F3B1}'), text: "Se déconnecter".to_string() });
        return rows;
    }
    if account.client_id.is_empty() {
        panel::stays_open(b + FIELD);
        rows.push(Row::Input { id: b + FIELD, placeholder: "Identifiant du client OAuth, puis Entrée".to_string(), value: String::new() });
        rows.push(Row::Note(match p {
            Provider::Google => "Google Cloud : client « Application de bureau »".to_string(),
            Provider::Microsoft => "Azure : application publique, redirection http://localhost".to_string(),
        }));
    } else if p.needs_secret() && account.client_secret.is_empty() {
        panel::stays_open(b + FIELD);
        rows.push(Row::Input { id: b + FIELD, placeholder: "Code secret du client, puis Entrée".to_string(), value: String::new() });
        rows.push(Row::Action { id: b + FORGET, glyph: Some('\u{E711}'), text: "Effacer l'identifiant".to_string() });
    } else {
        rows.push(Row::Action { id: b + SIGN_IN, glyph: Some('\u{E77B}'), text: "Se connecter dans le navigateur".to_string() });
        rows.push(Row::Action { id: b + FORGET, glyph: Some('\u{E711}'), text: "Effacer le client".to_string() });
    }
    if !said.is_empty() {
        rows.push(Row::Note(said));
    }
    rows
}

/// Both providers' lines (the clock's « Agendas en ligne » page).
pub fn rows(base: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    // One field per page: the first provider still waiting for its client gets it.
    let mut field_used = false;
    for p in PROVIDERS {
        let account = load(p);
        let wants_field = account.refresh_token.is_empty() && (account.client_id.is_empty() || (p.needs_secret() && account.client_secret.is_empty()));
        if wants_field && field_used {
            rows.push(Row::Section(p.name().to_string()));
            rows.push(Row::Note("Terminez d'abord le compte ci-dessus".to_string()));
            continue;
        }
        field_used |= wants_field;
        rows.extend(provider_rows(p, base));
    }
    rows.push(Row::Note("Lecture seule · jetons chiffrés pour ce compte Windows".to_string()));
    rows
}

/// A switch, an action or a field of `rows`: `offset` from their `base`.
pub fn toggle(offset: usize) {
    let Some(&p) = PROVIDERS.get(offset / PER) else { return };
    let mut account = load(p);
    match offset % PER {
        FIELD => {
            let text = panel::typed().trim().to_string();
            if text.is_empty() {
                return;
            }
            if account.client_id.is_empty() {
                account.client_id = text;
            } else {
                account.client_secret = text;
            }
            store(p, &account);
        }
        SIGN_IN => sign_in(p),
        REFRESH => {
            std::thread::spawn(move || sync_one(p));
        }
        SIGN_OUT => {
            account.refresh_token.clear();
            store(p, &account);
            if let Ok(mut a) = ACCESS.lock() {
                a.retain(|(i, _, _)| *i != p.index());
            }
            crate::agenda::clear_online(p.name());
            if p == Provider::Google {
                crate::mail::clear();
            }
            set_status(p, "");
        }
        FORGET => {
            store(p, &Account::default());
            set_status(p, "");
        }
        _ => {}
    }
}

pub fn command(_: HWND, _: usize) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_and_written() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(parse_time("1970-01-01T01:00:00+01:00"), Some(0));
        assert_eq!(parse_time("1970-01-01T00:00:10Z"), Some(10_000));
        assert_eq!(parse_time("1970-01-01T00:00:10.0000000"), Some(10_000));
        assert_eq!(parse_time("2026-12-18T13:30:00Z").map(rfc3339).as_deref(), Some("2026-12-18T13:30:00Z"));
        assert!(parse_time("2026-12-18").is_some());
    }

    #[test]
    fn queries_and_forms() {
        let q = query_params("/?code=4%2F0Ab&state=xy&scope=a+b");
        assert_eq!(q[0], ("code".to_string(), "4/0Ab".to_string()));
        assert_eq!(q[2].1, "a b");
        assert_eq!(form(&[("a", "1 2"), ("b", ""), ("c", "x")]), "a=1%202&c=x");
    }
}
