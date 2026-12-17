//! Cursor: the share of the month's included usage spent, as cursor.com's dashboard shows it.
//! The dashboard takes the session cookie Cursor's website sets, which is built from the access
//! token the Cursor editor keeps in its state database (or one given in CURSOR_SESSION_TOKEN).
//! Recent Cursor builds encrypt that token with Electron's safeStorage, whose key Windows' DPAPI
//! protects for the signed-in user; it is decrypted in memory only.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Poll, parse_iso8601, read_json, window};

const TOKEN_ENV: &str = "CURSOR_SESSION_TOKEN";
const TOKEN_KEY: &str = "cursorAuth/accessToken";
const SAFE_STORAGE_PREFIX: &str = "cursor-safe-storage:v1:";

pub fn poll() -> Poll {
    let Some(cookie) = session_cookie() else { return Poll::Absent };
    read(&cookie)
}

/// A profile's account: the sign-in kept in `dir`, a Cursor data folder (the one Cursor uses when
/// started with `--user-data-dir`, holding `User\globalStorage\state.vscdb` and `Local State`).
pub fn poll_in(dir: &Path) -> Poll {
    match stored_token_in(dir).and_then(|t| cookie_from_token(&t)) {
        Some(cookie) => read(&cookie),
        None => Poll::Absent,
    }
}

/// Asks Cursor for the usage of the account whose session cookie is `cookie`.
fn read(cookie: &str) -> Poll {
    let header = format!("WorkosCursorSessionToken={cookie}");
    let headers = [("Cookie", header.as_str())];
    let response = match crate::http::request("cursor.com", "/api/usage-summary", "Mozilla/5.0", &headers) {
        Ok(r) => r,
        Err(_) => return Poll::Failed("hors ligne".into(), None),
    };
    if response.status != 200 {
        return failure(&response);
    }
    let Ok(body) = serde_json::from_str::<Value>(&response.body) else { return Poll::Failed("réponse illisible".into(), None) };
    let windows = windows(&body);
    if windows.is_empty() {
        return Poll::Failed("réponse sans limites".into(), None);
    }
    Poll::Read(windows)
}

/// Why a request was refused, in the words Moorlet uses for every service.
fn failure(response: &crate::http::Response) -> Poll {
    match response.status {
        401 | 403 => Poll::Failed("connexion refusée : reconnectez Cursor".into(), None),
        429 => Poll::Failed("trop de demandes : nouvel essai plus tard".into(), Some(response.retry_after.unwrap_or(0))),
        s => Poll::Failed(format!("le service a répondu {s}"), None),
    }
}

/// The plan's windows: "Auto" (or the plan's total when Cursor gives no split) and "API", which
/// both run to the end of the billing month.
fn windows(body: &Value) -> Vec<crate::ai::Window> {
    let plan = &body["individualUsage"]["plan"];
    let resets_at = body["billingCycleEnd"].as_str().and_then(parse_iso8601);
    let mut windows = Vec::new();
    match (plan["autoPercentUsed"].as_f64(), plan["totalPercentUsed"].as_f64()) {
        (Some(auto), _) => windows.push(window("Mois, Auto", auto, resets_at)),
        (None, Some(total)) => windows.push(window("Mois", total, resets_at)),
        (None, None) => {}
    }
    if let Some(api) = plan["apiPercentUsed"].as_f64() {
        windows.push(window("Mois, API", api, resets_at));
    }
    windows
}

/// The dashboard's session cookie value: CURSOR_SESSION_TOKEN when set, else built from the
/// access token Cursor stored.
fn session_cookie() -> Option<String> {
    if let Some(token) = std::env::var(TOKEN_ENV).ok().filter(|t| !t.trim().is_empty()) {
        return normalize_cookie(&token);
    }
    cookie_from_token(&stored_token()?)
}

/// A cookie value as the user may have copied it: with or without its name, with "::" or its
/// URL-encoded form between user and token, or just the access token. A line break is refused,
/// since it would let the value add a header of its own.
fn normalize_cookie(token: &str) -> Option<String> {
    if token.contains(['\r', '\n']) {
        return None;
    }
    let token = token.trim();
    let token = token.strip_prefix("WorkosCursorSessionToken=").unwrap_or(token).trim();
    if token.is_empty() {
        None
    } else if token.contains("%3A%3A") {
        Some(token.to_string())
    } else if token.contains("::") {
        Some(token.replace("::", "%3A%3A"))
    } else {
        cookie_from_token(token).or_else(|| Some(token.to_string()))
    }
}

/// "{user}%3A%3A{token}", the user being the last part of the token's subject.
fn cookie_from_token(token: &str) -> Option<String> {
    let payload = base64_decode(token.split('.').nth(1)?)?;
    let claims: Value = serde_json::from_slice(&payload).ok()?;
    let subject = claims["sub"].as_str()?;
    let user = subject.rsplit_once('|').map_or(subject, |(_, id)| id);
    Some(format!("{user}%3A%3A{token}"))
}

/// Cursor's folder in the roaming AppData.
fn cursor_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("Cursor"))
}

/// The access token in Cursor's state database, decrypted when Cursor encrypted it.
fn stored_token() -> Option<String> {
    stored_token_in(&cursor_dir()?)
}

/// The same, in the Cursor data folder `dir`.
fn stored_token_in(dir: &Path) -> Option<String> {
    let database = dir.join("User").join("globalStorage").join("state.vscdb");
    if !database.is_file() {
        return None;
    }
    let token = match query_token(&database) {
        Ok(token) => token,
        // Cursor may hold the database in a way that refuses even readers: a copy is read instead.
        Err(_) => query_copy(&database),
    }?;
    decrypt_token(token, dir)
}

fn query_token(database: &Path) -> Result<Option<String>, String> {
    crate::sqlite::query_text(database, "SELECT value FROM ItemTable WHERE key = ?1", TOKEN_KEY).map(|t| t.filter(|t| !t.is_empty()))
}

/// Reads a copy of the database in the temporary folder, deleted right after.
fn query_copy(database: &Path) -> Option<String> {
    let copy = std::env::temp_dir().join(format!("moorlet-cursor-{}.vscdb", std::process::id()));
    std::fs::copy(database, &copy).ok()?;
    let token = query_token(&copy);
    let _ = std::fs::remove_file(&copy);
    token.ok().flatten()
}

/// The token itself: older builds store it plainly; Cursor 3.27 and later store
/// "cursor-safe-storage:v1:" then an Electron safeStorage value.
fn decrypt_token(token: String, dir: &Path) -> Option<String> {
    let Some(sealed) = token.strip_prefix(SAFE_STORAGE_PREFIX) else { return Some(token) };
    let state = read_json(&dir.join("Local State"))?;
    let key = os_crypt_key(&state)?;
    let plain = String::from_utf8(open_sealed(sealed, &key)?).ok()?;
    (!plain.is_empty()).then_some(plain)
}

/// The AES key Electron keeps in "Local State": base64 of "DPAPI" then the key protected by DPAPI.
fn os_crypt_key(state: &Value) -> Option<Vec<u8>> {
    let wrapped = base64_decode(state["os_crypt"]["encrypted_key"].as_str()?)?;
    dpapi_unprotect(wrapped.strip_prefix(b"DPAPI")?)
}

/// A safeStorage value: base64 of "v10", a 12-byte nonce, the ciphertext, then a 16-byte tag (AES-GCM).
fn open_sealed(value: &str, key: &[u8]) -> Option<Vec<u8>> {
    let blob = base64_decode(value)?;
    let body = blob.strip_prefix(b"v10")?;
    if body.len() < 12 + 16 {
        return None;
    }
    let (nonce, rest) = body.split_at(12);
    let (ciphertext, tag) = rest.split_at(rest.len() - 16);
    aes_gcm_decrypt(key, nonce, ciphertext, tag)
}

/// Base64 in either alphabet (standard or URL-safe), with or without padding.
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let input = input.trim_end_matches('=');
    if input.len() % 4 == 1 {
        return None;
    }
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
        }
    }
    Some(output)
}

// ---------- Windows cryptography (crypt32 and bcrypt, not among the enabled `windows` features) ----------

#[repr(C)]
struct Blob {
    size: u32,
    data: *mut u8,
}

#[repr(C)]
struct AuthenticatedCipherModeInfo {
    size: u32,
    version: u32,
    nonce: *mut u8,
    nonce_len: u32,
    auth_data: *mut u8,
    auth_data_len: u32,
    tag: *mut u8,
    tag_len: u32,
    mac_context: *mut u8,
    mac_context_len: u32,
    aad_len: u32,
    data_len: u64,
    flags: u32,
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptUnprotectData(input: *const Blob, description: *mut *mut u16, entropy: *const Blob, reserved: *mut c_void, prompt: *mut c_void, flags: u32, output: *mut Blob) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptOpenAlgorithmProvider(algorithm: *mut *mut c_void, id: *const u16, implementation: *const u16, flags: u32) -> i32;
    fn BCryptCloseAlgorithmProvider(algorithm: *mut c_void, flags: u32) -> i32;
    fn BCryptSetProperty(object: *mut c_void, property: *const u16, input: *const u8, input_len: u32, flags: u32) -> i32;
    fn BCryptGenerateSymmetricKey(algorithm: *mut c_void, key: *mut *mut c_void, object: *mut u8, object_len: u32, secret: *const u8, secret_len: u32, flags: u32) -> i32;
    fn BCryptDestroyKey(key: *mut c_void) -> i32;
    fn BCryptDecrypt(
        key: *mut c_void,
        input: *const u8,
        input_len: u32,
        padding: *const c_void,
        iv: *mut u8,
        iv_len: u32,
        output: *mut u8,
        output_len: u32,
        written: *mut u32,
        flags: u32,
    ) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Data DPAPI protected for the signed-in Windows user, unprotected without any prompt.
fn dpapi_unprotect(data: &[u8]) -> Option<Vec<u8>> {
    let input = Blob { size: u32::try_from(data.len()).ok()?, data: data.as_ptr() as *mut u8 };
    let mut output = Blob { size: 0, data: std::ptr::null_mut() };
    let ok = unsafe { CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), 0, &mut output) };
    if ok == 0 || output.data.is_null() {
        return None;
    }
    unsafe {
        let plain = std::slice::from_raw_parts(output.data, output.size as usize).to_vec();
        LocalFree(output.data as *mut c_void);
        Some(plain)
    }
}

/// AES-GCM decryption through Windows' CNG; None when the tag does not match.
fn aes_gcm_decrypt(key: &[u8], nonce: &[u8], ciphertext: &[u8], tag: &[u8]) -> Option<Vec<u8>> {
    let mut algorithm = std::ptr::null_mut();
    if unsafe { BCryptOpenAlgorithmProvider(&mut algorithm, wide("AES").as_ptr(), std::ptr::null(), 0) } != 0 {
        return None;
    }
    let plain = with_algorithm(algorithm, key, nonce, ciphertext, tag);
    unsafe { BCryptCloseAlgorithmProvider(algorithm, 0) };
    plain
}

fn with_algorithm(algorithm: *mut c_void, key: &[u8], nonce: &[u8], ciphertext: &[u8], tag: &[u8]) -> Option<Vec<u8>> {
    let gcm = wide("ChainingModeGCM");
    if unsafe { BCryptSetProperty(algorithm, wide("ChainingMode").as_ptr(), gcm.as_ptr() as *const u8, (gcm.len() * 2) as u32, 0) } != 0 {
        return None;
    }
    // A null key object lets CNG allocate it (Windows 7 and later).
    let mut handle = std::ptr::null_mut();
    if unsafe { BCryptGenerateSymmetricKey(algorithm, &mut handle, std::ptr::null_mut(), 0, key.as_ptr(), key.len() as u32, 0) } != 0 {
        return None;
    }
    let (mut nonce, mut tag) = (nonce.to_vec(), tag.to_vec());
    let info = AuthenticatedCipherModeInfo {
        size: std::mem::size_of::<AuthenticatedCipherModeInfo>() as u32,
        version: 1,
        nonce: nonce.as_mut_ptr(),
        nonce_len: nonce.len() as u32,
        auth_data: std::ptr::null_mut(),
        auth_data_len: 0,
        tag: tag.as_mut_ptr(),
        tag_len: tag.len() as u32,
        mac_context: std::ptr::null_mut(),
        mac_context_len: 0,
        aad_len: 0,
        data_len: 0,
        flags: 0,
    };
    let mut plain = vec![0u8; ciphertext.len()];
    let mut written = 0u32;
    let status = unsafe {
        BCryptDecrypt(
            handle,
            ciphertext.as_ptr(),
            ciphertext.len() as u32,
            &info as *const _ as *const c_void,
            std::ptr::null_mut(),
            0,
            plain.as_mut_ptr(),
            plain.len() as u32,
            &mut written,
            0,
        )
    };
    unsafe { BCryptDestroyKey(handle) };
    if status != 0 {
        return None;
    }
    plain.truncate(written as usize);
    Some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_cookie_from_a_token() {
        let jwt = "header.eyJzdWIiOiJhdXRoMHx1c2VyXzEyMyJ9.signature";
        assert_eq!(cookie_from_token(jwt).as_deref(), Some("user_123%3A%3Aheader.eyJzdWIiOiJhdXRoMHx1c2VyXzEyMyJ9.signature"));
        assert!(normalize_cookie("value\r\nInjected: yes").is_none());
        assert_eq!(decrypt_token(jwt.into(), Path::new("")).as_deref(), Some(jwt));
    }

    #[test]
    fn reads_the_plan_windows() {
        let body: Value = serde_json::from_str(
            r#"{"billingCycleEnd":"2026-08-25T19:27:24.000Z","individualUsage":{"plan":{"autoPercentUsed":12.5,"apiPercentUsed":3.0,"totalPercentUsed":10.0}}}"#,
        )
        .unwrap();
        let read = windows(&body);
        assert_eq!(read.len(), 2);
        assert_eq!((read[0].label.as_str(), read[0].percent), ("Mois, Auto", 12.5));
        assert_eq!((read[1].label.as_str(), read[1].percent), ("Mois, API", 3.0));
        assert!(read[0].resets_at.is_some());
    }

    #[test]
    #[ignore = "reads the signed-in Cursor session and calls cursor.com"]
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

#[cfg(test)]
mod folder_tests {
    use super::*;

    /// Reads the usual folder as a profile would: prints only a summary.
    #[test]
    #[ignore]
    fn live_in() {
        let dir = PathBuf::from(std::env::var("APPDATA").unwrap()).join("Cursor");
        match poll_in(&dir) {
            Poll::Read(w) => w.iter().for_each(|w| println!("{} : {:.1} %", w.label, w.percent)),
            Poll::Absent => println!("Absent"),
            Poll::Failed(m, _) => println!("Échec : {m}"),
        }
    }
}
