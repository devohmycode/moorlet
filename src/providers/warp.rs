//! Warp: the AI request allowance of the month, from the GraphQL endpoint the Warp app reads it
//! from, with the session the app (or the Warp TUI) stored, encrypted for this Windows user.

use std::ffi::c_void;
use std::sync::Mutex;

use serde_json::{Value, json};

use super::{Poll, parse_iso8601, window};
use crate::ai::now_ms;

const QUERY: &str = "query GetRequestLimitInfo($requestContext: RequestContext!) { user(requestContext: $requestContext) { __typename ... on UserOutput { user { requestLimitInfo { isUnlimited nextRefreshTime requestLimit requestsUsedSinceLastRefresh } } } } }";
/// Warp signs in through Firebase; this is the public web API key of its project, shipped in the
/// app, which exchanges a refresh token for an ID token.
const FIREBASE_PATH: &str = "/v1/token?key=AIzaSyBdy3O3S9hrdayLJxJ7mriBR4qgUaUygAs";
/// Session files of the desktop app and of the Warp TUI, under `%LOCALAPPDATA%\warp\Warp\data`.
const USER_FILES: [&str; 2] = ["dev.warp.Warp-User", "dev.warp.Warp.tui-User"];
/// An ID token is renewed this long before it expires.
const MARGIN_MS: u64 = 60_000;

/// An ID token renewed from the session's refresh token, kept in memory only: the session file
/// stays as Warp wrote it.
struct Renewed {
    refresh_token: String,
    id_token: String,
    expires_at: u64,
}

static RENEWED: Mutex<Option<Renewed>> = Mutex::new(None);

/// The ID token, its refresh token and when the ID token expires (Unix ms), from a session file.
struct Session {
    id_token: String,
    refresh_token: String,
    expires_at: Option<u64>,
}

pub fn poll() -> Poll {
    let Some(session) = session() else { return Poll::Absent };
    let token = match id_token(&session) {
        Ok(token) => token,
        Err(failed) => return failed,
    };
    let body = json!({
        "query": QUERY,
        "operationName": "GetRequestLimitInfo",
        "variables": {"requestContext": {"clientContext": {}, "osContext": {"category": "Windows"}}},
    });
    let bearer = format!("Bearer {token}");
    let headers = [("Authorization", bearer.as_str()), ("Content-Type", "application/json")];
    let response = match crate::http::send(
        "POST",
        "app.warp.dev",
        "/graphql/v2?op=GetRequestLimitInfo",
        "Moorlet/0.1",
        &headers,
        Some(body.to_string().as_bytes()),
    ) {
        Ok(r) => r,
        Err(_) => return Poll::Failed("hors ligne".into(), None),
    };
    match response.status {
        200 => {}
        401 | 403 => return expired(),
        429 => return Poll::Failed("trop de demandes : nouvel essai plus tard".into(), Some(response.retry_after.unwrap_or(0))),
        s => return Poll::Failed(format!("le service a répondu {s}"), None),
    }
    let Ok(body) = serde_json::from_str::<Value>(&response.body) else { return Poll::Failed("réponse illisible".into(), None) };
    let user = &body["data"]["user"];
    // Any other type is an error output, such as a session Warp no longer accepts.
    if user["__typename"].as_str() != Some("UserOutput") {
        return expired();
    }
    let limits = &user["user"]["requestLimitInfo"];
    if limits["isUnlimited"].as_bool() == Some(true) {
        return Poll::Failed("requêtes illimitées".into(), None);
    }
    let limit = limits["requestLimit"].as_f64().filter(|l| *l > 0.0);
    let used = limits["requestsUsedSinceLastRefresh"].as_f64().filter(|u| u.is_finite());
    match (limit, used) {
        (Some(limit), Some(used)) => {
            let resets_at = limits["nextRefreshTime"].as_str().and_then(parse_iso8601);
            Poll::Read(vec![window("Mois", used / limit * 100.0, resets_at)])
        }
        _ => Poll::Failed("réponse sans limites".into(), None),
    }
}

fn expired() -> Poll {
    Poll::Failed("connexion expirée : reconnectez-vous dans Warp".into(), None)
}

/// The stored ID token while it is valid, otherwise one renewed from the refresh token (and kept
/// until it expires). Firebase does not rotate refresh tokens, so renewing leaves Warp's session
/// untouched.
fn id_token(session: &Session) -> Result<String, Poll> {
    let now = now_ms();
    if !session.id_token.is_empty() && session.expires_at.is_some_and(|at| at > now + MARGIN_MS) {
        return Ok(session.id_token.clone());
    }
    if session.refresh_token.is_empty() {
        return Err(expired());
    }
    let mut renewed = RENEWED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = renewed.as_ref().filter(|r| r.refresh_token == session.refresh_token && r.expires_at > now + MARGIN_MS) {
        return Ok(r.id_token.clone());
    }
    let (id_token, lifetime) = renew(&session.refresh_token)?;
    *renewed = Some(Renewed { refresh_token: session.refresh_token.clone(), id_token: id_token.clone(), expires_at: now + lifetime * 1000 });
    Ok(id_token)
}

/// A new ID token and its lifetime in seconds, from Google's token service for Firebase.
fn renew(refresh_token: &str) -> Result<(String, u64), Poll> {
    let body = json!({"grant_type": "refresh_token", "refresh_token": refresh_token}).to_string();
    let headers = [("Content-Type", "application/json")];
    let response = crate::http::send("POST", "securetoken.googleapis.com", FIREBASE_PATH, "Moorlet/0.1", &headers, Some(body.as_bytes()))
        .map_err(|_| Poll::Failed("hors ligne".into(), None))?;
    match response.status {
        200 => {}
        // A revoked or signed-out session: Warp has to sign in again.
        400 | 401 | 403 => return Err(expired()),
        s => return Err(Poll::Failed(format!("renouvellement refusé ({s})"), None)),
    }
    let token: Value = serde_json::from_str(&response.body).map_err(|_| Poll::Failed("réponse illisible".into(), None))?;
    let id_token = token["id_token"].as_str().filter(|t| !t.is_empty()).ok_or_else(|| Poll::Failed("réponse illisible".into(), None))?;
    let lifetime = token["expires_in"].as_str().and_then(|s| s.trim().parse().ok()).unwrap_or(3600);
    Ok((id_token.to_string(), lifetime))
}

/// The most recently written session, of the desktop app or the TUI, that holds a token.
fn session() -> Option<Session> {
    let dir = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join("warp").join("Warp").join("data");
    USER_FILES
        .iter()
        .filter_map(|name| {
            let path = dir.join(name);
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            let user: Value = serde_json::from_slice(&unprotect(&std::fs::read(&path).ok()?)?).ok()?;
            let token = &user["id_token"];
            let text = |field: &str| token[field].as_str().unwrap_or_default().trim().to_string();
            let session = Session {
                id_token: text("id_token"),
                refresh_token: text("refresh_token"),
                expires_at: token["expiration_time"].as_str().and_then(parse_iso8601),
            };
            (!session.id_token.is_empty() || !session.refresh_token.is_empty()).then_some((modified, session))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, session)| session)
}

// ---------- DPAPI (read only) ----------

#[repr(C)]
struct Blob {
    size: u32,
    data: *mut u8,
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptUnprotectData(
        input: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

/// A blob sealed with DPAPI for the current Windows user, opened without any prompt.
fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
    const UI_FORBIDDEN: u32 = 1;
    let input = Blob { size: sealed.len() as u32, data: sealed.as_ptr() as *mut u8 };
    let mut output = Blob { size: 0, data: std::ptr::null_mut() };
    let (none, nothing) = (std::ptr::null(), std::ptr::null_mut());
    if unsafe { CryptUnprotectData(&input, std::ptr::null_mut(), none, nothing, nothing, UI_FORBIDDEN, &mut output) } == 0
        || output.data.is_null()
    {
        return None;
    }
    let plain = unsafe { std::slice::from_raw_parts(output.data, output.size as usize).to_vec() };
    unsafe { LocalFree(output.data as *mut c_void) };
    Some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valid_stored_token_is_used_as_is() {
        let session = Session { id_token: "stored".into(), refresh_token: "r".into(), expires_at: parse_iso8601("2999-01-01T00:00:00Z") };
        assert_eq!(id_token(&session).ok().as_deref(), Some("stored"));
    }

    #[test]
    fn a_session_without_refresh_token_needs_a_new_sign_in() {
        let session = Session { id_token: "stored".into(), refresh_token: String::new(), expires_at: Some(0) };
        assert!(matches!(id_token(&session), Err(Poll::Failed(..))));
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
