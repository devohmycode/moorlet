//! The battery levels of wireless devices (mice, keyboards, game controllers, headphones), for the
//! menu bar.
//!
//! Windows keeps a connected Bluetooth device's battery level on its device node, under the
//! property `{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2` (the level its Settings page shows). Asking
//! Windows for every present device takes a moment, so a background thread does it every
//! `EVERY` and the bar reads the last answer (`latest`).

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows::Foundation::IReference;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::*;
use windows_collections::IIterable;

const BATTERY_LEVEL: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";
const EVERY: Duration = Duration::from_secs(60);

/// A device and its battery level.
#[derive(Clone, PartialEq, Debug)]
pub struct Device {
    pub name: String,
    pub percent: u8,
    /// A Segoe Fluent Icons glyph for its kind, guessed from its name.
    pub glyph: char,
}

static LATEST: OnceLock<Arc<Mutex<Vec<Device>>>> = OnceLock::new();

/// Starts the background reader (once).
pub fn start() {
    let shared = LATEST.get_or_init(|| Arc::new(Mutex::new(Vec::new()))).clone();
    std::thread::spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        loop {
            if let Ok(found) = read_devices() {
                remember(&found);
                if let Ok(mut latest) = shared.lock() {
                    *latest = found;
                }
            }
            std::thread::sleep(EVERY);
        }
    });
}

/// The devices with a battery level, as last read.
pub fn latest() -> Vec<Device> {
    LATEST.get().and_then(|l| l.lock().ok().map(|l| l.clone())).unwrap_or_default()
}

/// A device seen before: its last level, and when it was last seen (Unix milliseconds).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Seen {
    pub name: String,
    pub percent: u8,
    pub seen: u64,
}

fn seen_file() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("moorlet").join("devices.json")
}

fn load_seen() -> Vec<Seen> {
    std::fs::read_to_string(seen_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Keeps each device present with its level and the time now, so that it shows "asleep" once it
/// is gone; written next to the file, then put in its place.
fn remember(present: &[Device]) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut seen = load_seen();
    for d in present {
        seen.retain(|s| s.name != d.name);
        seen.push(Seen { name: d.name.clone(), percent: d.percent, seen: now });
    }
    let path = seen_file();
    let Some(dir) = path.parent() else { return };
    let _ = std::fs::create_dir_all(dir);
    if let Ok(text) = serde_json::to_string_pretty(&seen) {
        let temporary = dir.join("devices.json.tmp");
        if std::fs::write(&temporary, text).is_ok() {
            let _ = std::fs::rename(&temporary, &path);
        }
    }
}

/// The devices seen before that are not present now, the most recent first.
pub fn asleep() -> Vec<Seen> {
    let present: Vec<String> = latest().into_iter().map(|d| d.name).collect();
    let mut gone: Vec<Seen> = load_seen().into_iter().filter(|s| !present.contains(&s.name)).collect();
    gone.sort_by(|a, b| b.seen.cmp(&a.seen));
    gone
}

fn read_devices() -> Result<Vec<Device>> {
    let properties: IIterable<HSTRING> = vec![HSTRING::from(BATTERY_LEVEL)].into();
    let all = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &HSTRING::from("System.Devices.Present:=System.StructuredQueryType.Boolean#True"),
        &properties,
        DeviceInformationKind::Device,
    )?
    .join()?;
    let key = HSTRING::from(BATTERY_LEVEL);
    let mut devices = Vec::new();
    for i in 0..all.Size()? {
        let info = all.GetAt(i)?;
        let Ok(value) = info.Properties()?.Lookup(&key) else { continue };
        let Ok(level) = value.cast::<IReference<u8>>().and_then(|r| r.Value()) else { continue };
        let name = info.Name()?.to_string();
        if devices.iter().any(|d: &Device| d.name == name) {
            continue;
        }
        devices.push(Device { glyph: glyph_for(&name), name, percent: level.min(100) });
    }
    devices.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(devices)
}

fn glyph_for(name: &str) -> char {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["controller", "gamepad", "manette", "xbox", "dualsense", "dualshock", "joy-con"]) {
        '\u{E7FC}'
    } else if has(&["keyboard", "keys", "clavier", "keychron"]) {
        '\u{E765}'
    } else if has(&["mouse", "souris", "trackball", "logi m", "mx master", "mx anywhere"]) {
        '\u{E962}'
    } else if has(&["headphone", "headset", "buds", "airpods", "casque", "ear", "wh-", "wf-"]) {
        '\u{E7F6}'
    } else {
        // Bluetooth.
        '\u{E702}'
    }
}
