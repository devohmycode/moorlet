//! Factory Droid: the 5-hour, weekly and monthly windows of token-rate-limit plans, or the monthly
//! Standard allowance of the older plans, with the session the Droid CLI stored (encrypted) or an
//! API key the user set.

use std::ffi::c_void;

use serde_json::Value;

use super::{Poll, home, parse_iso8601, window};
use crate::ai::{Window, now_ms};

const HOST: &str = "api.factory.ai";
/// The rolling windows of token-rate-limit plans, as the Factory web app shows them.
const LIMITS_PATH: &str = "/api/billing/limits";
/// The Standard token allowance of the older monthly plans.
const SUBSCRIPTION_PATH: &str = "/api/organization/subscription/usage?useCache=true";
/// Credential Manager entry holding the AES key of `auth.v2.keyring`.
const KEYRING_TARGET: &str = "Factory CLI/auth-encryption-key";

pub fn poll() -> Poll {
    let Some((token, from_cli)) = credential() else { return Poll::Absent };
    read_limits(&token, from_cli)
}

/// A profile's account: the session the CLI stored in `dir`, a `.factory` folder or the folder
/// holding one (as when `FACTORY_HOME_OVERRIDE` points there).
pub fn poll_in(dir: &std::path::Path) -> Poll {
    let session = session_in(dir).or_else(|| session_in(&dir.join(".factory")));
    match session {
        Some(token) => read_limits(&token, true),
        None => Poll::Absent,
    }
}

/// Asks Factory for the limits of the account whose token is `token`.
fn read_limits(token: &str, from_cli: bool) -> Poll {
    let token = token.to_string();
    let limits = match get(LIMITS_PATH, &token, from_cli) {
        Ok(body) => body,
        Err(failed) => return failed,
    };
    if let Some(windows) = limit_windows(&limits, now_ms()) {
        return Poll::Read(windows);
    }
    let subscription = match get(SUBSCRIPTION_PATH, &token, from_cli) {
        Ok(body) => body,
        Err(failed) => return failed,
    };
    match subscription_window(&subscription) {
        Some(w) => Poll::Read(vec![w]),
        None => Poll::Failed("réponse sans limites".into(), None),
    }
}

/// The JSON body of a GET to Factory's API, or why it failed.
fn get(path: &str, token: &str, from_cli: bool) -> Result<Value, Poll> {
    let bearer = format!("Bearer {token}");
    let headers = [("Authorization", bearer.as_str()), ("Accept", "application/json")];
    let response = crate::http::request(HOST, path, "Moorlet/0.1", &headers).map_err(|_| Poll::Failed("hors ligne".into(), None))?;
    match response.status {
        200 => serde_json::from_str(&response.body).map_err(|_| Poll::Failed("réponse illisible".into(), None)),
        // The CLI owns its session and renews it whenever it runs: renewing it here would rotate the
        // refresh token out from under it.
        401 | 403 if from_cli => Err(Poll::Failed("connexion expirée : elle se renouvelle au prochain usage de Droid".into(), None)),
        401 | 403 => Err(Poll::Failed("clé FACTORY_API_KEY refusée".into(), None)),
        429 => Err(Poll::Failed("trop de demandes : nouvel essai plus tard".into(), Some(response.retry_after.unwrap_or(0)))),
        s => Err(Poll::Failed(format!("le service a répondu {s}"), None)),
    }
}

/// The plan's own windows (`standard`; `core` is the overage pool), or None on an older plan.
fn limit_windows(limits: &Value, now: u64) -> Option<Vec<Window>> {
    if limits["usesTokenRateLimitsBilling"].as_bool() != Some(true) {
        return None;
    }
    let pools = limits["limits"]["standard"].as_object()?;
    Some(
        [("fiveHour", "Session (5 h)"), ("weekly", "Semaine"), ("monthly", "Mois")]
            .iter()
            .filter_map(|(field, label)| {
                let w = pools.get(*field)?;
                let percent = w["usedPercent"].as_f64().filter(|p| p.is_finite())?;
                // windowEnd is null while the window has not started.
                let resets_at = timestamp(&w["windowEnd"]).or_else(|| {
                    let seconds = w["secondsRemaining"].as_f64().filter(|s| *s >= 0.0)?;
                    Some(now + (seconds * 1000.0) as u64)
                });
                Some(window(label, percent, resets_at))
            })
            .collect(),
    )
}

/// The older plans' one monthly Standard allowance.
fn subscription_window(subscription: &Value) -> Option<Window> {
    let period = &subscription["usage"];
    let ratio = period["standard"]["usedRatio"].as_f64().filter(|r| r.is_finite())?;
    Some(window("Mois", ratio * 100.0, timestamp(&period["endDate"])))
}

/// ISO 8601 text, or Unix seconds or milliseconds, as Unix milliseconds.
fn timestamp(value: &Value) -> Option<u64> {
    match value {
        Value::String(text) => parse_iso8601(text),
        Value::Number(number) => {
            let n = number.as_f64().filter(|n| n.is_finite() && *n > 0.0)?;
            // Seconds stay below 1e11 until the year 5138.
            Some(if n >= 1e11 { n as u64 } else { (n * 1000.0) as u64 })
        }
        _ => None,
    }
}

// ---------- The sign-in ----------

/// An API key the user set wins (false: not the CLI's session); otherwise the session the CLI
/// stored, newest storage format first.
fn credential() -> Option<(String, bool)> {
    if let Some(key) = std::env::var("FACTORY_API_KEY").ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        return Some((key, false));
    }
    session_in(&home().join(".factory")).map(|token| (token, true))
}

/// The session the CLI stored in the `.factory` folder `dir`, newest storage format first.
fn session_in(dir: &std::path::Path) -> Option<String> {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
    let keyring = || decrypt_envelope(&read("auth.v2.keyring")?, &super::copilot::generic_credential(KEYRING_TARGET)?);
    // Written instead of the keyring when FACTORY_DISABLE_KEYRING is set.
    let key_file = || decrypt_envelope(&read("auth.v2.file")?, &read("auth.v2.key")?);
    let legacy = || read("auth.json");
    let sources: [&dyn Fn() -> Option<String>; 3] = [&keyring, &key_file, &legacy];
    sources.iter().find_map(|source| access_token(&source()?))
}

fn access_token(json: &str) -> Option<String> {
    let auth: Value = serde_json::from_str(json).ok()?;
    let token = auth["access_token"].as_str()?.trim();
    (!token.is_empty() && !token.bytes().any(|b| matches!(b, b'\r' | b'\n'))).then(|| token.to_string())
}

/// `iv:tag:ciphertext`, each base64, sealed with AES-256-GCM under the base64 `key`.
fn decrypt_envelope(envelope: &str, key: &str) -> Option<String> {
    let mut parts = envelope.trim().split(':');
    let (iv, tag, ciphertext) = (base64(parts.next()?)?, base64(parts.next()?)?, base64(parts.next()?)?);
    if parts.next().is_some() {
        return None;
    }
    String::from_utf8(aes_gcm_open(&base64(key)?, &iv, &ciphertext, &tag)?).ok()
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim().trim_end_matches('=');
    if text.len() % 4 == 1 {
        return None;
    }
    let mut output = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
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

// ---------- AES-GCM ----------

/// AES-GCM with any IV length. The CLI uses 16-byte IVs, which CNG's own GCM mode rejects, so GCM
/// is assembled here from AES blocks (NIST SP 800-38D).
fn aes_gcm_open(key: &[u8], iv: &[u8], ciphertext: &[u8], tag: &[u8]) -> Option<Vec<u8>> {
    if iv.is_empty() || tag.len() != 16 {
        return None;
    }
    let h = u128::from_be_bytes(aes_ecb(key, &[0; 16])?.try_into().ok()?);
    let j0 = if iv.len() == 12 {
        let mut block = [0u8; 16];
        block[..12].copy_from_slice(iv);
        block[15] = 1;
        u128::from_be_bytes(block)
    } else {
        gf_mul(ghash(h, iv) ^ ((iv.len() as u128) * 8), h)
    };
    // One ECB pass over E(J0) and every counter block.
    let blocks = ciphertext.len().div_ceil(16);
    let counters: Vec<u8> = (0..=blocks).flat_map(|i| inc32(j0, i as u32).to_be_bytes()).collect();
    let keystream = aes_ecb(key, &counters)?;
    let (tag_mask, keystream) = keystream.split_at(16);
    let expected = gf_mul(ghash(h, ciphertext) ^ ((ciphertext.len() as u128) * 8), h) ^ u128::from_be_bytes(tag_mask.try_into().ok()?);
    // Compared in constant time.
    if expected.to_be_bytes().iter().zip(tag).fold(0u8, |acc, (a, b)| acc | (a ^ b)) != 0 {
        return None;
    }
    Some(ciphertext.iter().zip(keystream).map(|(c, k)| c ^ k).collect())
}

/// `block` with its low 32 bits advanced by `step`, wrapping.
fn inc32(block: u128, step: u32) -> u128 {
    (block & !0xFFFF_FFFF) | (block as u32).wrapping_add(step) as u128
}

fn ghash(h: u128, data: &[u8]) -> u128 {
    data.chunks(16).fold(0, |state, chunk| {
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);
        gf_mul(state ^ u128::from_be_bytes(block), h)
    })
}

/// Multiplication in GF(2^128) with GCM's bit order.
fn gf_mul(x: u128, y: u128) -> u128 {
    const R: u128 = 0xE1 << 120;
    let (mut product, mut v) = (0u128, y);
    for bit in (0..128).rev() {
        if (x >> bit) & 1 == 1 {
            product ^= v;
        }
        v = if v & 1 == 1 { (v >> 1) ^ R } else { v >> 1 };
    }
    product
}

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptOpenAlgorithmProvider(algorithm: *mut *mut c_void, id: *const u16, implementation: *const u16, flags: u32) -> i32;
    fn BCryptSetProperty(object: *mut c_void, property: *const u16, input: *const u8, size: u32, flags: u32) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn BCryptGenerateSymmetricKey(
        algorithm: *mut c_void,
        key: *mut *mut c_void,
        object: *mut u8,
        object_size: u32,
        secret: *const u8,
        secret_size: u32,
        flags: u32,
    ) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn BCryptEncrypt(
        key: *mut c_void,
        input: *const u8,
        input_size: u32,
        padding: *const c_void,
        iv: *mut u8,
        iv_size: u32,
        output: *mut u8,
        output_size: u32,
        written: *mut u32,
        flags: u32,
    ) -> i32;
    fn BCryptDestroyKey(key: *mut c_void) -> i32;
    fn BCryptCloseAlgorithmProvider(algorithm: *mut c_void, flags: u32) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// AES-ECB encryption of whole 16-byte blocks through CNG.
fn aes_ecb(key: &[u8], blocks: &[u8]) -> Option<Vec<u8>> {
    if !matches!(key.len(), 16 | 24 | 32) || blocks.len() % 16 != 0 {
        return None;
    }
    let mut algorithm: *mut c_void = std::ptr::null_mut();
    if unsafe { BCryptOpenAlgorithmProvider(&mut algorithm, wide("AES").as_ptr(), std::ptr::null(), 0) } < 0 {
        return None;
    }
    let ecb: Vec<u8> = wide("ChainingModeECB").iter().flat_map(|u| u.to_le_bytes()).collect();
    let mut output = None;
    unsafe {
        if BCryptSetProperty(algorithm, wide("ChainingMode").as_ptr(), ecb.as_ptr(), ecb.len() as u32, 0) >= 0 {
            let mut handle: *mut c_void = std::ptr::null_mut();
            if BCryptGenerateSymmetricKey(algorithm, &mut handle, std::ptr::null_mut(), 0, key.as_ptr(), key.len() as u32, 0) >= 0 {
                let mut encrypted = vec![0u8; blocks.len()];
                let mut written = 0u32;
                let status = BCryptEncrypt(
                    handle,
                    blocks.as_ptr(),
                    blocks.len() as u32,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    0,
                    encrypted.as_mut_ptr(),
                    encrypted.len() as u32,
                    &mut written,
                    0,
                );
                if status >= 0 && written as usize == blocks.len() {
                    output = Some(encrypted);
                }
                BCryptDestroyKey(handle);
            }
        }
        BCryptCloseAlgorithmProvider(algorithm, 0);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sealed with a reference AES-GCM implementation and a 16-byte IV, the shape the CLI writes.
    const ENVELOPE: &str = "ZGVmZ2hpamtsbW5vcHFycw==:E5FRi0OlNH5O3IovN9azkg==:\
        o5EiModxVKvtjcLiIrnOX3gQdqKyjMIn5/JxCOuSdKAkteGnBaXB+yN9bXg=";
    const KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";

    #[test]
    fn opens_the_cli_envelope() {
        let json = decrypt_envelope(ENVELOPE, KEY).unwrap();
        assert_eq!(access_token(&json).as_deref(), Some("a.b.c"));
        assert!(decrypt_envelope(&ENVELOPE.replace("o5Ei", "o5Ej"), KEY).is_none());
        assert!(decrypt_envelope(ENVELOPE, "AQECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").is_none());
    }

    #[test]
    fn gcm_matches_the_nist_vector() {
        // GCM specification test case 3 (AES-128, 96-bit IV, no AAD).
        let hex = |t: &str| (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).unwrap()).collect::<Vec<_>>();
        let plaintext = hex(concat!(
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
            "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255"
        ));
        let ciphertext = hex(concat!(
            "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e",
            "21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091473f5985"
        ));
        let opened = aes_gcm_open(
            &hex("feffe9928665731c6d6a8f9467308308"),
            &hex("cafebabefacedbaddecaf888"),
            &ciphertext,
            &hex("4d5c2af327cd64a62cf35abd2ba6fab4"),
        );
        assert_eq!(opened.unwrap(), plaintext);
    }

    #[test]
    fn maps_token_rate_limit_windows() {
        let limits: Value = serde_json::from_str(
            r#"{"usesTokenRateLimitsBilling": true, "limits": {
                "standard": {
                    "fiveHour": {"usedPercent": 20, "windowEnd": "2026-09-30T13:15:31.601Z", "secondsRemaining": 16441},
                    "weekly": {"usedPercent": 9, "windowEnd": null, "secondsRemaining": 100},
                    "monthly": {"usedPercent": 150, "windowEnd": null, "secondsRemaining": null}},
                "core": {"fiveHour": {"usedPercent": 0}}}}"#,
        )
        .unwrap();
        let w = limit_windows(&limits, 1_000).unwrap();
        assert_eq!(w.len(), 3);
        assert_eq!((w[0].label.as_str(), w[0].percent), ("Session (5 h)", 20.0));
        assert_eq!(w[0].resets_at, parse_iso8601("2026-09-30T13:15:31Z"));
        assert_eq!(w[1].resets_at, Some(101_000));
        assert_eq!((w[2].percent, w[2].resets_at), (100.0, None));
    }

    #[test]
    fn older_plans_fall_back_to_the_standard_allowance() {
        assert!(limit_windows(&serde_json::json!({"usesTokenRateLimitsBilling": false}), 0).is_none());
        let subscription = serde_json::json!({"usage": {"endDate": 1_788_332_400_000u64, "standard": {"usedRatio": 0.5}}});
        let w = subscription_window(&subscription).unwrap();
        assert_eq!((w.label.as_str(), w.percent, w.resets_at), ("Mois", 50.0, Some(1_788_332_400_000)));
        assert_eq!(timestamp(&serde_json::json!(1_788_332_400)), Some(1_788_332_400_000));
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
mod folder_tests {
    use super::*;

    /// Reads the home folder as a profile would (it holds `.factory`): prints only a summary.
    #[test]
    #[ignore]
    fn live_in() {
        match poll_in(&home()) {
            Poll::Read(w) => w.iter().for_each(|w| println!("{} : {:.1} %", w.label, w.percent)),
            Poll::Absent => println!("Absent"),
            Poll::Failed(m, _) => println!("Échec : {m}"),
        }
    }
}
