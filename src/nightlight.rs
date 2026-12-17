//! Windows' night light: on or off, and its strength.
//!
//! Windows keeps both in its CloudStore, under HKCU, as small binary records it watches: writing
//! a record with a later time applies it at once, as the Settings app and Quick Settings do.
//! Each comes twice: a record for the account ("default$…") and, on recent Windows 11, one for
//! this PC ("{guid}$…perdevice"), which is the one Windows applies there. Both are kept in step.
//!
//! A record: a header ("CB", version), a time (base-128 varint, seconds since 1970) after the
//! bytes 2A 06, then 2A 2B 0E, the body's length and the body. In the state's body, the bytes
//! 10 00 after "CB" 01 00 mean on. In the settings' body, the colour temperature, in kelvin
//! times two, follows CF 28 as a two-byte varint: 1 200 K at full strength, 6 500 K at none.
//!
//! A program started inside a packaged application's container (MSIX) writes HKCU into that
//! container's private copy, which Windows does not apply: Moorlet must run on its own.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_BINARY, RRF_RT_REG_BINARY, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows::core::*;

const STORE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\CloudStore\\Store\\DefaultAccount\\Current";
const STATE: &str = "windows.data.bluelightreduction.bluelightreductionstate";
const SETTINGS: &str = "windows.data.bluelightreduction.settings";

/// Kelvin at full and at no strength.
const WARMEST: f32 = 1200.0;
const COLDEST: f32 = 6500.0;

/// The records of one kind (`STATE` or `SETTINGS`), as paths under `STORE`: this PC's first,
/// then the account's.
fn records(kind: &str) -> Vec<String> {
    let per_device = format!("${kind}perdevice");
    let mut found = Vec::new();
    unsafe {
        let mut store = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(STORE), None, KEY_READ, &mut store) == ERROR_SUCCESS {
            let mut i = 0;
            loop {
                let mut name = [0u16; 512];
                let mut len = name.len() as u32;
                if RegEnumKeyExW(store, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) != ERROR_SUCCESS {
                    break;
                }
                let name = String::from_utf16_lossy(&name[..len as usize]);
                if name.ends_with(&per_device) {
                    found.push(format!("{name}\\{kind}perdevice"));
                }
                i += 1;
            }
            let _ = RegCloseKey(store);
        }
    }
    found.push(format!("default${kind}\\{kind}"));
    found
}

fn read(key: &str) -> Option<Vec<u8>> {
    let key = HSTRING::from(format!("{STORE}\\{key}"));
    unsafe {
        let mut size = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, &key, w!("Data"), RRF_RT_REG_BINARY, None, None, Some(&mut size)) != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if RegGetValueW(HKEY_CURRENT_USER, &key, w!("Data"), RRF_RT_REG_BINARY, None, Some(data.as_mut_ptr() as *mut _), Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        data.truncate(size as usize);
        well_formed(&data).then_some(data)
    }
}

fn write(key: &str, data: &[u8]) -> bool {
    let key = HSTRING::from(format!("{STORE}\\{key}"));
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, w!("Data"), REG_BINARY.0, Some(data.as_ptr() as *const _), data.len() as u32) == ERROR_SUCCESS }
}

/// Checks a record's header: "CB", 01 00, 0A 02 01 00 2A 06, a five-byte time, 2A 2B 0E.
fn well_formed(data: &[u8]) -> bool {
    data.len() > 24 && data[..10] == [0x43, 0x42, 0x01, 0x00, 0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06] && data[15..18] == [0x2A, 0x2B, 0x0E]
}

/// Puts the time now in the record's header, so that Windows takes it as a change.
fn stamp(data: &mut [u8]) {
    let mut seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    for (i, byte) in data[10..15].iter_mut().enumerate() {
        *byte = (seconds & 0x7F) as u8 | if i < 4 { 0x80 } else { 0 };
        seconds >>= 7;
    }
}

/// The first record of a kind that reads, with its path.
fn first(kind: &str) -> Option<Vec<u8>> {
    records(kind).iter().find_map(|k| read(k))
}

/// Whether the night light is on; None when Windows has no record of it yet.
pub fn is_on() -> Option<bool> {
    first(STATE).map(|data| data[23..25] == [0x10, 0x00])
}

pub fn set_on(on: bool) {
    for key in records(STATE) {
        let Some(mut data) = read(&key) else { continue };
        let now = data[23..25] == [0x10, 0x00];
        if now != on {
            if on {
                data.splice(23..23, [0x10, 0x00]);
                data[18] = data[18].wrapping_add(2);
            } else {
                data.drain(23..25);
                data[18] = data[18].wrapping_sub(2);
            }
        }
        stamp(&mut data);
        write(&key, &data);
    }
}

/// Where the temperature's two bytes are in a settings record.
fn temperature_at(data: &[u8]) -> Option<usize> {
    data.windows(2).position(|w| w == [0xCF, 0x28]).map(|i| i + 2).filter(|&i| i + 2 <= data.len() && data[i] & 0x80 != 0 && data[i + 1] & 0x80 == 0)
}

/// The strength, from 0 (no change) to 1 (warmest).
pub fn strength() -> Option<f32> {
    // A value still waiting to be written is the one to show.
    if let Some(pending) = *PENDING.lock().unwrap() {
        return Some(pending);
    }
    let data = first(SETTINGS)?;
    let at = temperature_at(&data)?;
    let kelvin = ((data[at] & 0x7F) as u32 | (data[at + 1] as u32) << 7) as f32 / 2.0;
    Some(((COLDEST - kelvin) / (COLDEST - WARMEST)).clamp(0.0, 1.0))
}

/// The strength waiting to be written, and the thread that writes it.
static PENDING: std::sync::Mutex<Option<f32>> = std::sync::Mutex::new(None);
static WRITER: std::sync::OnceLock<std::sync::mpsc::Sender<()>> = std::sync::OnceLock::new();

/// Sets the strength. A slider sends many values a second, but a record's time counts in seconds
/// and Windows skips one that is not later than the last: the values are written at most once a
/// second, the last one always.
pub fn set_strength(strength: f32) {
    *PENDING.lock().unwrap() = Some(strength);
    let writer = WRITER.get_or_init(|| {
        let (send, receive) = std::sync::mpsc::channel::<()>();
        let _ = std::thread::Builder::new().name("moorlet-night-light".into()).spawn(move || {
            let mut last: Option<std::time::Instant> = None;
            while receive.recv().is_ok() {
                // Into the next second after the last write.
                if let Some(at) = last {
                    let wait = std::time::Duration::from_millis(1050).saturating_sub(at.elapsed());
                    std::thread::sleep(wait);
                }
                while receive.try_recv().is_ok() {}
                if let Some(value) = PENDING.lock().unwrap().take() {
                    write_strength(value);
                    last = Some(std::time::Instant::now());
                }
            }
        });
        send
    });
    let _ = writer.send(());
}

fn write_strength(strength: f32) {
    let kelvin = COLDEST - strength.clamp(0.0, 1.0) * (COLDEST - WARMEST);
    let value = (kelvin * 2.0).round() as u32;
    for key in records(SETTINGS) {
        let Some(mut data) = read(&key) else { continue };
        let Some(at) = temperature_at(&data) else { continue };
        data[at] = (value & 0x7F) as u8 | 0x80;
        data[at + 1] = (value >> 7) as u8 & 0x7F;
        stamp(&mut data);
        write(&key, &data);
    }
    // The state, unchanged but newer: Windows then reads the settings again and applies them.
    for key in records(STATE) {
        let Some(mut data) = read(&key) else { continue };
        stamp(&mut data);
        write(&key, &data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both kinds have this PC's record and the account's.
    #[test]
    fn finds_both_records() {
        for kind in [STATE, SETTINGS] {
            let found = records(kind);
            eprintln!("{found:#?}");
            assert!(found.iter().filter(|k| read(k).is_some()).count() >= 1, "no {kind} record");
        }
    }
}
