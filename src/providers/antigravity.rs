//! Antigravity: the Gemini quota, and the quota of the Claude and GPT models Antigravity offers.
//! Antigravity keeps its Google sign-in in the Windows Credential Manager ("gemini:antigravity");
//! it is read there, renewed in memory when it has expired, and sent to Google's Cloud Code
//! service, which reports both quota groups in one answer.

use std::collections::hash_map::DefaultHasher;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};

use super::{Poll, parse_iso8601, window};
use crate::ai::{Window, now_ms};

/// Where Antigravity stores its sign-in in the Windows Credential Manager.
const CREDENTIAL_TARGET: &str = "gemini:antigravity";
/// Google's token service, which renews an access token from Antigravity's refresh token.
const TOKEN_HOST: &str = "oauth2.googleapis.com";
/// Cloud Code hosts, tried in the order Antigravity uses: the daily ones leave the Gemini group
/// out of their summary, which only the production one reports.
const HOSTS: &[&str] = &["daily-cloudcode-pa.googleapis.com", "daily-cloudcode-pa.sandbox.googleapis.com", "cloudcode-pa.googleapis.com"];
/// A token this close to its expiry (milliseconds) is renewed before use.
const EXPIRY_SKEW: u64 = 60_000;
/// Both modes are polled in the same cycle: the second reuses the first one's reading this long
/// (milliseconds) instead of asking again.
const SHARED_READING_TTL: u64 = 20_000;
/// Version announced when no Antigravity install can be read: the quota summary leaves the Gemini
/// group out for a client older than 2.30 or one that states no version.
const FALLBACK_VERSION: (u16, u16, u16) = (2, 33, 0);

/// `claude`: the Claude and GPT models Antigravity offers, rather than Gemini.
pub fn poll(claude: bool) -> Poll {
    match shared_reading() {
        Ok(None) => Poll::Absent,
        Ok(Some(split)) => match if claude { split.claude } else { split.gemini } {
            Some(windows) => Poll::Read(windows),
            None => Poll::Failed("réponse sans quota pour ces modèles".into(), None),
        },
        Err(error) => error.into_poll(),
    }
}

// ---------- Errors ----------

/// Why Antigravity could not be read; never carries a token.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Error {
    /// The sign-in was refused, or could not be renewed.
    Auth,
    /// The service answered with this status, and the seconds a 429 asks to wait.
    Status(u32, Option<u64>),
    /// No answer at all.
    Offline,
    /// An answer that is not what was expected.
    Unreadable,
}

impl Error {
    fn into_poll(self) -> Poll {
        match self {
            Error::Auth => Poll::Failed("connexion refusée : reconnectez Antigravity".into(), None),
            Error::Status(429, wait) => Poll::Failed("trop de demandes : nouvel essai plus tard".into(), Some(wait.unwrap_or(0))),
            Error::Status(status, _) => Poll::Failed(format!("le service a répondu {status}"), None),
            Error::Offline => Poll::Failed("hors ligne".into(), None),
            Error::Unreadable => Poll::Failed("réponse illisible".into(), None),
        }
    }
}

/// Sends a POST and keeps a successful answer; 401 and 403 become `Auth`.
fn post(host: &str, path: &str, agent: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<crate::http::Response, Error> {
    let response = crate::http::send("POST", host, path, agent, headers, Some(body)).map_err(|_| Error::Offline)?;
    match response.status {
        200..=299 => Ok(response),
        401 | 403 => Err(Error::Auth),
        status => Err(Error::Status(status, response.retry_after)),
    }
}

// ---------- One reading for both modes ----------

/// Each group's windows, as one answer reports them.
#[derive(Clone, Default, Debug, PartialEq)]
struct Split {
    gemini: Option<Vec<Window>>,
    claude: Option<Vec<Window>>,
}

impl Split {
    fn is_empty(&self) -> bool {
        self.gemini.is_none() && self.claude.is_none()
    }

    fn is_complete(&self) -> bool {
        self.gemini.is_some() && self.claude.is_some()
    }

    /// A group still missing takes `other`'s reading; a group already found keeps its own.
    fn fill_from(&mut self, other: Split) {
        if self.gemini.is_none() {
            self.gemini = other.gemini;
        }
        if self.claude.is_none() {
            self.claude = other.claude;
        }
    }
}

/// None when Antigravity is not signed in on this PC.
type Reading = Result<Option<Split>, Error>;

static SHARED: Mutex<Option<(u64, Reading)>> = Mutex::new(None);

/// The lock is held while reading, so the second mode waits for the request in flight and takes
/// its result rather than sending its own.
fn shared_reading() -> Reading {
    let mut shared = SHARED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = now_ms();
    if let Some((at, reading)) = shared.as_ref()
        && now.saturating_sub(*at) < SHARED_READING_TTL
    {
        return reading.clone();
    }
    let reading = read();
    *shared = Some((now, reading.clone()));
    reading
}

fn read() -> Reading {
    let Some(sign_in) = read_sign_in() else { return Ok(None) };
    with_token(&sign_in, read_usage, renew).map(Some)
}

// ---------- Sign-in and token renewal ----------

/// The token part of the JSON Antigravity stores in the Credential Manager.
struct SignIn {
    access_token: String,
    refresh_token: Option<String>,
    /// When the access token expires, in Unix milliseconds, when stored.
    expires_at: Option<u64>,
}

fn read_sign_in() -> Option<SignIn> {
    let text = read_generic_credential(CREDENTIAL_TARGET)?;
    sign_in_from_json(&serde_json::from_str(&text).ok()?)
}

fn sign_in_from_json(value: &Value) -> Option<SignIn> {
    let token = &value["token"];
    let access_token = token["access_token"].as_str().unwrap_or_default().to_string();
    let refresh_token = token["refresh_token"].as_str().filter(|t| !t.is_empty()).map(str::to_string);
    if access_token.is_empty() && refresh_token.is_none() {
        return None;
    }
    let expires_at = token["expiry"].as_str().and_then(parse_iso8601);
    Some(SignIn { access_token, refresh_token, expires_at })
}

/// A token renewed by Moorlet, kept in memory only, with the refresh token it came from (as a
/// hash) so that a new sign-in is not answered with the old account's token.
struct Renewed {
    token: String,
    expires_at: u64,
    from: u64,
}

static RENEWED: Mutex<Option<Renewed>> = Mutex::new(None);

fn hash_of(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn is_fresh(expires_at: Option<u64>) -> bool {
    expires_at.is_none_or(|at| at > now_ms() + EXPIRY_SKEW)
}

/// The token to send: the stored one while it is valid, else one renewed earlier and still
/// valid, else a new renewal. A token the service refuses is renewed once and the request sent
/// again.
fn with_token<T>(sign_in: &SignIn, fetch: impl Fn(&str) -> Result<T, Error>, renew: impl Fn(&str) -> Result<(String, u64), Error>) -> Result<T, Error> {
    let refresh = sign_in.refresh_token.as_deref();
    let renew_now = |refresh: &str| -> Result<String, Error> {
        let (token, expires_at) = renew(refresh)?;
        *RENEWED.lock().unwrap_or_else(|p| p.into_inner()) = Some(Renewed { token: token.clone(), expires_at, from: hash_of(refresh) });
        Ok(token)
    };
    let cached = || {
        let renewed = RENEWED.lock().unwrap_or_else(|p| p.into_inner());
        renewed.as_ref().filter(|r| refresh.is_some_and(|f| hash_of(f) == r.from) && is_fresh(Some(r.expires_at))).map(|r| r.token.clone())
    };

    let mut renewed = false;
    let token = if !sign_in.access_token.is_empty() && is_fresh(sign_in.expires_at) {
        sign_in.access_token.clone()
    } else if let Some(token) = cached() {
        token
    } else if let Some(refresh) = refresh {
        renewed = true;
        renew_now(refresh)?
    } else {
        return Err(Error::Auth);
    };
    match fetch(&token) {
        Err(Error::Auth) if !renewed => {
            let Some(refresh) = refresh else { return Err(Error::Auth) };
            fetch(&renew_now(refresh)?)
        }
        result => result,
    }
}

/// Renews the access token with each OAuth client found in Antigravity's own programs: the one
/// that issued the refresh token is not known, and a client that is not it is refused.
fn renew(refresh_token: &str) -> Result<(String, u64), Error> {
    for (client_id, client_secret) in installed_oauth_clients() {
        let form = form_encode(&[("client_id", &client_id), ("client_secret", &client_secret), ("refresh_token", refresh_token), ("grant_type", "refresh_token")]);
        let headers = [("Content-Type", "application/x-www-form-urlencoded")];
        let response = crate::http::send("POST", TOKEN_HOST, "/token", "Moorlet/0.1", &headers, Some(form.as_bytes())).map_err(|_| Error::Offline)?;
        match renewal_from_response(response.status, &response.body, response.retry_after) {
            // A refused client may simply not be the one that issued this token.
            Err(Error::Auth) => continue,
            // Network, rate-limit and server failures stay retryable: stop here.
            result => return result,
        }
    }
    Err(Error::Auth)
}

/// The new token and its expiry (Unix milliseconds) from Google's answer.
fn renewal_from_response(status: u32, body: &str, retry_after: Option<u64>) -> Result<(String, u64), Error> {
    match status {
        200..=299 => {}
        401 | 403 => return Err(Error::Auth),
        400 => {
            let error = serde_json::from_str::<Value>(body).ok().and_then(|v| v["error"].as_str().map(str::to_string));
            return Err(match error.as_deref() {
                Some("invalid_grant" | "invalid_client" | "unauthorized_client") => Error::Auth,
                _ => Error::Status(400, None),
            });
        }
        status => return Err(Error::Status(status, retry_after)),
    }
    let value: Value = serde_json::from_str(body).map_err(|_| Error::Unreadable)?;
    let token = value["access_token"].as_str().filter(|t| !t.is_empty()).ok_or(Error::Unreadable)?;
    let lifetime = value["expires_in"].as_u64().unwrap_or(3600);
    Ok((token.to_string(), now_ms() + lifetime * 1000))
}

/// `application/x-www-form-urlencoded`: everything but unreserved characters is percent-encoded.
fn form_encode(fields: &[(&str, &str)]) -> String {
    let encode = |text: &str| {
        text.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    fields.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&")
}

/// The OAuth clients built into Antigravity's language server (or its command-line tool), the
/// same ones it renews its own token with.
fn installed_oauth_clients() -> Vec<(String, String)> {
    let mut paths = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        paths.push(local.join("Programs/Antigravity/resources/bin/language_server.exe"));
        paths.push(local.join("agy/bin/agy.exe"));
    }
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        paths.push(PathBuf::from(program_files).join("Antigravity/resources/bin/language_server.exe"));
    }
    paths.iter().filter_map(|path| std::fs::read(path).ok()).map(|bytes| oauth_clients_from_binary(&bytes)).find(|clients| !clients.is_empty()).unwrap_or_default()
}

/// Every pairing of a Google client id ("digits-hash.apps.googleusercontent.com") with a client
/// secret ("GOCSPX-" and 28 characters) found in a program's bytes.
fn oauth_clients_from_binary(bytes: &[u8]) -> Vec<(String, String)> {
    const ID_SUFFIX: &[u8] = b".apps.googleusercontent.com";
    const SECRET_PREFIX: &[u8] = b"GOCSPX-";
    let mut ids: Vec<String> = Vec::new();
    let mut secrets: Vec<String> = Vec::new();
    let word = |b: &u8| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'-');
    for run in bytes.split(|b| !b.is_ascii_alphanumeric() && !matches!(*b, b'.' | b'_' | b'-')) {
        for suffix_at in run.windows(ID_SUFFIX.len()).enumerate().filter(|(_, part)| *part == ID_SUFFIX).map(|(i, _)| i) {
            for hyphen in (0..suffix_at).filter(|&i| run[i] == b'-') {
                let mut start = hyphen;
                while start > 0 && run[start - 1].is_ascii_digit() {
                    start -= 1;
                }
                let hash = &run[hyphen + 1..suffix_at];
                if hyphen - start < 10 || !(20..=80).contains(&hash.len()) || !hash.iter().all(word) {
                    continue;
                }
                if let Ok(id) = std::str::from_utf8(&run[start..suffix_at + ID_SUFFIX.len()])
                    && !ids.iter().any(|known| known == id)
                {
                    ids.push(id.to_string());
                }
            }
        }
        for start in run.windows(SECRET_PREFIX.len()).enumerate().filter(|(_, part)| *part == SECRET_PREFIX).map(|(i, _)| i) {
            if let Some(candidate) = run.get(start..start + 35)
                && candidate.iter().all(word)
                && let Ok(secret) = std::str::from_utf8(candidate)
                && !secrets.iter().any(|known| known == secret)
            {
                secrets.push(secret.to_string());
            }
        }
    }
    ids.iter().flat_map(|id| secrets.iter().map(move |secret| (id.clone(), secret.clone()))).collect()
}

// ---------- Windows Credential Manager ----------

#[repr(C)]
struct CredentialW {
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

#[link(name = "Advapi32")]
unsafe extern "system" {
    fn CredReadW(target_name: *const u16, kind: u32, flags: u32, credential: *mut *mut CredentialW) -> i32;
    fn CredFree(buffer: *mut c_void);
}

/// The text of a generic credential, read only (CredReadW never changes it).
fn read_generic_credential(target: &str) -> Option<String> {
    const CRED_TYPE_GENERIC: u32 = 1;
    let target: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut credential: *mut CredentialW = std::ptr::null_mut();
    unsafe {
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) == 0 || credential.is_null() {
            return None;
        }
        let c = &*credential;
        let text = (c.blob_size > 0 && !c.blob.is_null()).then(|| String::from_utf8(std::slice::from_raw_parts(c.blob, c.blob_size as usize).to_vec()).ok()).flatten();
        CredFree(credential as *mut c_void);
        text
    }
}

// ---------- Client version ----------

#[link(name = "version")]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(filename: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(filename: *const u16, handle: u32, len: u32, data: *mut c_void) -> i32;
    fn VerQueryValueW(block: *const c_void, sub_block: *const u16, buffer: *mut *mut c_void, len: *mut u32) -> i32;
}

/// The user agent of the installed Antigravity, read once: the service answers by client version.
fn user_agent() -> &'static str {
    static AGENT: OnceLock<String> = OnceLock::new();
    AGENT.get_or_init(|| user_agent_for(installed_version()))
}

fn user_agent_for(version: Option<(u16, u16, u16)>) -> String {
    let (major, minor, patch) = version.unwrap_or(FALLBACK_VERSION);
    format!("antigravity/{major}.{minor}.{patch} windows/amd64")
}

fn installed_version() -> Option<(u16, u16, u16)> {
    let mut paths = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        paths.push(PathBuf::from(local).join("Programs/Antigravity/Antigravity.exe"));
    }
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        paths.push(PathBuf::from(program_files).join("Antigravity/Antigravity.exe"));
    }
    paths.iter().find_map(|path| file_version(path))
}

/// The fixed file version (major, minor, build) of a program's version resource.
fn file_version(path: &Path) -> Option<(u16, u16, u16)> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // The root block of the resource: a single backslash.
    let root = [0x5Cu16, 0];
    unsafe {
        let mut handle = 0;
        let size = GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut info: *mut c_void = std::ptr::null_mut();
        let mut len = 0;
        if VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut info, &mut len) == 0 || info.is_null() || len < 16 {
            return None;
        }
        // VS_FIXEDFILEINFO starts with: signature, struct version, file version high, low.
        let fields = std::ptr::read_unaligned(info.cast::<[u32; 4]>());
        Some(((fields[2] >> 16) as u16, fields[2] as u16, (fields[3] >> 16) as u16))
    }
}

// ---------- Cloud Code requests ----------

fn read_usage(token: &str) -> Result<Split, Error> {
    let bearer = format!("Bearer {token}");
    let headers = [("Authorization", bearer.as_str()), ("Content-Type", "application/json")];
    let call = |host: &str, method: &str, body: Value| -> Result<Value, Error> {
        let response = post(host, &format!("/v1internal:{method}"), user_agent(), &headers, body.to_string().as_bytes())?;
        serde_json::from_str(&response.body).map_err(|_| Error::Unreadable)
    };
    read_hosts(
        HOSTS,
        |host| {
            let answer = call(host, "loadCodeAssist", json!({ "metadata": { "ideType": "ANTIGRAVITY" } }))?;
            Ok(answer["cloudaicompanionProject"].as_str().filter(|p| !p.is_empty()).map(str::to_string))
        },
        |host, project| non_empty(split_from_summary(&call(host, "retrieveUserQuotaSummary", json!({ "project": project }))?)),
        |host, project| {
            let body = project.map_or_else(|| json!({}), |project| json!({ "project": project }));
            non_empty(split_from_models(&call(host, "fetchAvailableModels", body)?))
        },
    )
}

fn non_empty(split: Split) -> Result<Split, Error> {
    if split.is_empty() { Err(Error::Unreadable) } else { Ok(split) }
}

/// Each host's summary is read until both groups are found. A group no summary reported then
/// takes the per-model quota of the first host that answered.
fn read_hosts(
    hosts: &[&str],
    project_of: impl Fn(&str) -> Result<Option<String>, Error>,
    summary_of: impl Fn(&str, &str) -> Result<Split, Error>,
    models_of: impl Fn(&str, Option<&str>) -> Result<Split, Error>,
) -> Result<Split, Error> {
    let mut refused = false;
    let mut last_error = Error::Offline;
    let mut split = Split::default();
    let mut answered = Vec::new();
    for &host in hosts {
        let project = match project_of(host) {
            Ok(project) => project,
            Err(Error::Auth) => {
                refused = true;
                continue;
            }
            Err(error) => {
                last_error = error;
                continue;
            }
        };
        if let Some(project) = project.as_deref() {
            match summary_of(host, project) {
                Ok(summary) => {
                    split.fill_from(summary);
                    if split.is_complete() {
                        return Ok(split);
                    }
                }
                Err(Error::Auth) => {
                    refused = true;
                    continue;
                }
                Err(_) => {}
            }
        }
        answered.push((host, project));
    }
    for (host, project) in answered {
        match models_of(host, project.as_deref()) {
            Ok(models) => {
                split.fill_from(models);
                return Ok(split);
            }
            Err(Error::Auth) => refused = true,
            Err(error) => last_error = error,
        }
    }
    if !split.is_empty() {
        Ok(split)
    } else if refused {
        Err(Error::Auth)
    } else {
        Err(last_error)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Group {
    Gemini,
    Claude,
}

/// A share used (0 to 100) and its reset time from a quota that states what remains (0 to 1).
fn used_and_reset(quota: &Value) -> Option<(f64, Option<u64>)> {
    let remaining = quota["remainingFraction"].as_f64()?.clamp(0.0, 1.0);
    Some(((1.0 - remaining) * 100.0, quota["resetTime"].as_str().and_then(parse_iso8601)))
}

/// Each summary group goes to the mode it matches; a group matching neither, or a second group
/// matching the same mode, is left out.
fn split_from_summary(response: &Value) -> Split {
    let mut split = Split::default();
    for group in response["groups"].as_array().into_iter().flatten() {
        let Some(kind) = summary_group(group) else { continue };
        let slot = match kind {
            Group::Gemini => &mut split.gemini,
            Group::Claude => &mut split.claude,
        };
        if slot.is_none() {
            *slot = windows_from_summary_group(group);
        }
    }
    split
}

/// The five-hour window ("Session") then the weekly one ("Semaine").
fn windows_from_summary_group(group: &Value) -> Option<Vec<Window>> {
    let buckets = group["buckets"].as_array()?;
    let find = |name: &str| buckets.iter().filter(|b| b["window"].as_str().is_some_and(|w| w.eq_ignore_ascii_case(name))).find_map(used_and_reset);
    let windows: Vec<Window> =
        [("5h", "Session"), ("weekly", "Semaine")].iter().filter_map(|(name, label)| find(name).map(|(percent, reset)| window(label, percent, reset))).collect();
    (!windows.is_empty()).then_some(windows)
}

/// A group is known by its bucket ids first ("gemini-…", "3p-…"), then by its display name.
fn summary_group(group: &Value) -> Option<Group> {
    for bucket in group["buckets"].as_array().into_iter().flatten() {
        let id = bucket["bucketId"].as_str().unwrap_or_default().to_ascii_lowercase();
        if id.starts_with("gemini-") {
            return Some(Group::Gemini);
        }
        if id.starts_with("3p-") {
            return Some(Group::Claude);
        }
    }
    let name = group["displayName"].as_str()?.to_ascii_lowercase();
    if name.contains("gemini") {
        Some(Group::Gemini)
    } else if name.contains("claude") || name.contains("gpt") {
        Some(Group::Claude)
    } else {
        None
    }
}

fn model_group(model: &str) -> Option<Group> {
    if model.starts_with("gemini") {
        Some(Group::Gemini)
    } else if model.starts_with("claude") || model.starts_with("gpt") {
        Some(Group::Claude)
    } else {
        None
    }
}

/// The fallback reading: the most used model of each group, as one "Session" window.
fn split_from_models(response: &Value) -> Split {
    let mut best: [Option<(f64, Option<u64>)>; 2] = [None, None];
    for (model, info) in response["models"].as_object().into_iter().flatten() {
        let (Some(group), Some(quota)) = (model_group(model), used_and_reset(&info["quotaInfo"])) else { continue };
        let slot = &mut best[group as usize];
        if slot.is_none_or(|current| quota.0 > current.0 || (quota.0 == current.0 && quota.1 > current.1)) {
            *slot = Some(quota);
        }
    }
    let to_windows = |quota: Option<(f64, Option<u64>)>| quota.map(|(percent, reset)| vec![window("Session", percent, reset)]);
    Split { gemini: to_windows(best[0]), claude: to_windows(best[1]) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn reads_summary_groups() {
        let summary = json!({ "groups": [
            { "displayName": "Gemini", "buckets": [
                { "bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.75, "resetTime": "2026-12-16T15:04:05Z" },
                { "bucketId": "gemini-week", "window": "weekly", "remainingFraction": 0.5 } ] },
            { "displayName": "Claude and GPT", "buckets": [ { "window": "weekly", "remainingFraction": 1.0 } ] } ] });
        let split = split_from_summary(&summary);
        let gemini = split.gemini.unwrap();
        assert_eq!((gemini[0].label.as_str(), gemini[0].percent, gemini[0].resets_at), ("Session", 25.0, Some(1_797_433_445_000)));
        assert_eq!((gemini[1].label.as_str(), gemini[1].percent), ("Semaine", 50.0));
        assert_eq!(split.claude.unwrap()[0].label, "Semaine");
    }

    #[test]
    fn falls_back_to_the_most_used_model() {
        let models = json!({ "models": {
            "gemini-3-pro": { "quotaInfo": { "remainingFraction": 0.9 } },
            "gemini-3-flash": { "quotaInfo": { "remainingFraction": 0.4 } },
            "claude-sonnet": { "quotaInfo": { "remainingFraction": 1.0 } },
            "other": { "quotaInfo": { "remainingFraction": 0.0 } } } });
        let split = split_from_models(&models);
        assert!((split.gemini.unwrap()[0].percent - 60.0).abs() < 1e-9);
        assert_eq!(split.claude.unwrap()[0].percent, 0.0);
    }

    #[test]
    fn later_hosts_fill_a_missing_group() {
        let gemini = || Some(vec![window("Session", 1.0, None)]);
        let split = read_hosts(
            &["daily", "prod"],
            |_| Ok(Some("p".into())),
            |host, _| Ok(if host == "daily" { Split { gemini: None, claude: gemini() } } else { Split { gemini: gemini(), claude: None } }),
            |_, _| panic!("no fallback needed"),
        )
        .unwrap();
        assert!(split.is_complete());
    }

    #[test]
    fn a_refused_token_is_renewed_once() {
        let sign_in = SignIn { access_token: "old".into(), refresh_token: Some("refresh-test".into()), expires_at: None };
        let (calls, renewals) = (Cell::new(0), Cell::new(0));
        let result = with_token(
            &sign_in,
            |token| {
                calls.set(calls.get() + 1);
                if token == "old" { Err(Error::Auth) } else { Ok(()) }
            },
            |_| {
                renewals.set(renewals.get() + 1);
                Ok(("new".into(), now_ms() + 3_600_000))
            },
        );
        assert!(result.is_ok());
        assert_eq!((calls.get(), renewals.get()), (2, 1));
        *RENEWED.lock().unwrap() = None;
    }

    #[test]
    fn renewal_answers() {
        assert!(matches!(renewal_from_response(200, r#"{"access_token":"x","expires_in":60}"#, None), Ok((t, _)) if t == "x"));
        assert_eq!(renewal_from_response(400, r#"{"error":"invalid_grant"}"#, None), Err(Error::Auth));
        assert_eq!(renewal_from_response(429, "", Some(30)), Err(Error::Status(429, Some(30))));
        assert_eq!(renewal_from_response(200, "{}", None), Err(Error::Unreadable));
    }

    #[test]
    fn finds_oauth_clients_in_a_program() {
        let mut bytes = b"\0123456789012-hash_12345678901234567890.apps.googleusercontent.com\0GOCSPX-".to_vec();
        bytes.extend_from_slice(&[b'1'; 28]);
        assert_eq!(oauth_clients_from_binary(&bytes).len(), 1);
        assert_eq!(form_encode(&[("a", "b/c d")]), "a=b%2Fc%20d");
        assert_eq!(user_agent_for(None), "antigravity/2.33.0 windows/amd64");
    }

    /// Reads both modes with this PC's own Antigravity sign-in; prints no secret.
    #[test]
    #[ignore]
    fn live() {
        for claude in [false, true] {
            let mode = if claude { "Antigravity Claude" } else { "Antigravity" };
            match poll(claude) {
                Poll::Read(windows) => {
                    for w in windows {
                        println!("{mode}: {} {:.1} % (reset {:?})", w.label, w.percent, w.resets_at);
                    }
                }
                Poll::Absent => println!("{mode}: absent"),
                Poll::Failed(message, wait) => println!("{mode}: échec : {message} (attente {wait:?})"),
            }
        }
    }
}
