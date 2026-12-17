//! External screens' own settings over DDC/CI, as PowerToys' PowerDisplay does: brightness,
//! contrast, volume and input.
//!
//! A screen answers DDC/CI slowly (tens of milliseconds a reading, a second or more for its list
//! of capabilities) and sometimes not at all: all of it runs on a thread of its own. The panel
//! reads what that thread last found and hands it changes; the thread reads the screens only
//! while the panel asks for them, and lets a change settle before reading again.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::core::BOOL;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Feature {
    Brightness,
    Contrast,
    Volume,
    Input,
}

impl Feature {
    fn code(self) -> u8 {
        match self {
            Feature::Brightness => 0x10,
            Feature::Contrast => 0x12,
            Feature::Volume => 0x62,
            Feature::Input => 0x60,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Level {
    pub value: u32,
    pub max: u32,
}

impl Level {
    pub fn fraction(&self) -> f32 {
        if self.max == 0 { 0.0 } else { self.value as f32 / self.max as f32 }
    }
}

#[derive(Clone, Debug)]
pub struct Monitor {
    /// Windows' name for its output, such as \\.\DISPLAY2: how changes find it again.
    pub key: String,
    pub name: String,
    pub brightness: Option<Level>,
    pub contrast: Option<Level>,
    pub volume: Option<Level>,
    /// The input in use and those the screen lists.
    pub input: Option<(u32, Vec<u32>)>,
}

/// What the thread last found, and whether it has looked at least once.
static FOUND: Mutex<(Vec<Monitor>, bool)> = Mutex::new((Vec::new(), false));
/// When the panel last asked.
static WANTED: Mutex<Option<Instant>> = Mutex::new(None);
static CHANGES: OnceLock<Mutex<Sender<(String, Feature, u32)>>> = OnceLock::new();

/// How often the screens are read while the panel is open, and how long a change settles.
const EVERY: Duration = Duration::from_secs(2);
const SETTLE: Duration = Duration::from_millis(1500);
/// Without the panel for this long, the thread lets the screens go.
const IDLE: Duration = Duration::from_secs(6);

fn changes() -> &'static Mutex<Sender<(String, Feature, u32)>> {
    CHANGES.get_or_init(|| {
        let (send, receive) = channel();
        std::thread::Builder::new().name("moorlet-ddc".into()).spawn(move || worker(receive)).ok();
        Mutex::new(send)
    })
}

/// The external screens with settings to change, as last read; asking keeps them read.
/// The flag is false until the first look is done.
pub fn current() -> (Vec<Monitor>, bool) {
    *WANTED.lock().unwrap() = Some(Instant::now());
    let _ = changes().lock().unwrap().send((String::new(), Feature::Brightness, 0));
    FOUND.lock().unwrap().clone()
}

/// Changes a setting; the panel shows the new value at once.
pub fn set(key: &str, feature: Feature, value: u32) {
    if let Some(m) = FOUND.lock().unwrap().0.iter_mut().find(|m| m.key == key) {
        let level = match feature {
            Feature::Brightness => &mut m.brightness,
            Feature::Contrast => &mut m.contrast,
            Feature::Volume => &mut m.volume,
            Feature::Input => {
                if let Some((current, _)) = &mut m.input {
                    *current = value;
                }
                &mut None
            }
        };
        if let Some(l) = level {
            l.value = value.min(l.max);
        }
    }
    let _ = changes().lock().unwrap().send((key.to_string(), feature, value));
}

/// An input's usual name (MCCS codes).
pub fn input_name(code: u32) -> String {
    match code {
        0x01 => "VGA 1".into(),
        0x02 => "VGA 2".into(),
        0x03 => "DVI 1".into(),
        0x04 => "DVI 2".into(),
        0x0F => "DisplayPort 1".into(),
        0x10 => "DisplayPort 2".into(),
        0x11 => "HDMI 1".into(),
        0x12 => "HDMI 2".into(),
        0x13 => "HDMI 3".into(),
        0x1B => "USB-C".into(),
        other => format!("Entrée {other:#04x}"),
    }
}

/// A screen opened for DDC/CI.
struct Physical {
    key: String,
    name: String,
    handle: HANDLE,
}

impl Drop for Physical {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyPhysicalMonitor(self.handle);
        }
    }
}

/// What a screen says it supports: its VCP codes, and its inputs.
#[derive(Clone, Default)]
struct Capabilities {
    codes: Vec<u8>,
    inputs: Vec<u32>,
}

fn worker(receive: Receiver<(String, Feature, u32)>) {
    let mut screens: Vec<Physical> = Vec::new();
    let mut capabilities: HashMap<String, Capabilities> = HashMap::new();
    let mut last_read: Option<Instant> = None;
    let mut last_change: Option<Instant> = None;
    loop {
        // Changes coming in a burst (a slider dragged) are sent once each, the last value.
        let mut pending: Vec<(String, Feature, u32)> = Vec::new();
        match receive.recv_timeout(EVERY) {
            Ok(c) => pending.push(c),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(c) = receive.try_recv() {
            pending.push(c);
        }
        let mut latest: Vec<(String, Feature, u32)> = Vec::new();
        for c in pending.into_iter().filter(|c| !c.0.is_empty()) {
            latest.retain(|l| !(l.0 == c.0 && l.1 == c.1));
            latest.push(c);
        }

        let wanted = WANTED.lock().unwrap().is_some_and(|at| at.elapsed() < IDLE);
        if !wanted && latest.is_empty() {
            if !screens.is_empty() {
                screens.clear();
                capabilities.clear();
                last_read = None;
            }
            continue;
        }
        if screens.is_empty() {
            screens = open_all();
        }
        for (key, feature, value) in &latest {
            if let Some(s) = screens.iter().find(|s| &s.key == key) {
                unsafe { SetVCPFeature(s.handle, feature.code(), *value) };
                last_change = Some(Instant::now());
            }
        }
        if !latest.is_empty() {
            // Let the screen apply it; the next pass reads it back.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let settled = last_change.is_none_or(|at| at.elapsed() >= SETTLE);
        let due = last_read.is_none_or(|at| at.elapsed() >= EVERY);
        if settled && due {
            screens = open_all();
            let found: Vec<Monitor> = screens.iter().filter_map(|s| read(s, &mut capabilities)).collect();
            *FOUND.lock().unwrap() = (found, true);
            last_read = Some(Instant::now());
        }
    }
}

fn level(handle: HANDLE, code: u8) -> Option<Level> {
    let (mut value, mut max) = (0u32, 0u32);
    let ok = unsafe { GetVCPFeatureAndVCPFeatureReply(handle, code, None, &mut value, Some(&mut max)) } != 0;
    (ok && max > 0 && max <= 65535 && value <= max).then_some(Level { value, max })
}

fn read(screen: &Physical, capabilities: &mut HashMap<String, Capabilities>) -> Option<Monitor> {
    let caps = capabilities.entry(screen.key.clone()).or_insert_with(|| ask_capabilities(screen.handle)).clone();
    let brightness = level(screen.handle, 0x10);
    let contrast = level(screen.handle, 0x12);
    // Volume only on screens that list it: others can answer with anything.
    let volume = if caps.codes.contains(&0x62) { level(screen.handle, 0x62) } else { None };
    let input = (caps.inputs.len() >= 2)
        .then(|| {
            let mut value = 0u32;
            (unsafe { GetVCPFeatureAndVCPFeatureReply(screen.handle, 0x60, None, &mut value, None) } != 0).then(|| (value & 0xFF, caps.inputs.clone()))
        })
        .flatten();
    if brightness.is_none() && contrast.is_none() && volume.is_none() && input.is_none() {
        return None;
    }
    Some(Monitor { key: screen.key.clone(), name: screen.name.clone(), brightness, contrast, volume, input })
}

fn ask_capabilities(handle: HANDLE) -> Capabilities {
    let mut len = 0u32;
    if unsafe { GetCapabilitiesStringLength(handle, &mut len) } == 0 || !(1..=16384).contains(&len) {
        return Capabilities::default();
    }
    let mut buffer = vec![0u8; len as usize];
    if unsafe { CapabilitiesRequestAndCapabilitiesReply(handle, &mut buffer) } == 0 {
        return Capabilities::default();
    }
    parse_capabilities(&String::from_utf8_lossy(&buffer))
}

/// Reads the vcp(...) list of a capabilities string: its codes, and the values listed for 60.
fn parse_capabilities(text: &str) -> Capabilities {
    let lower = text.to_ascii_lowercase();
    let Some((_, body)) = lower.split_once("vcp(") else { return Capabilities::default() };
    let mut caps = Capabilities::default();
    let mut rest = body.trim_start();
    while let Some(code) = rest.get(..2).and_then(|c| u8::from_str_radix(c, 16).ok()) {
        caps.codes.push(code);
        rest = rest[2..].trim_start();
        if let Some(list) = rest.strip_prefix('(') {
            let Some((values, after)) = list.split_once(')') else { break };
            if code == 0x60 {
                caps.inputs = values.split_ascii_whitespace().filter_map(|v| u32::from_str_radix(v, 16).ok()).filter(|v| (1..=0x1B).contains(v)).collect();
                caps.inputs.dedup();
            }
            rest = after.trim_start();
        }
    }
    caps
}

/// Each external screen's name and output, by output (\\.\DISPLAYn); built-in screens are left
/// out, their brightness goes through Windows.
fn external_names() -> HashMap<String, String> {
    let mut names = HashMap::new();
    unsafe {
        let (mut n, mut m) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n, &mut m).is_err() {
            return names;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); m as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut n, paths.as_mut_ptr(), &mut m, modes.as_mut_ptr(), None).is_err() {
            return names;
        }
        for path in paths.iter().take(n as usize) {
            let internal = matches!(
                path.targetInfo.outputTechnology,
                DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
            );
            if internal {
                continue;
            }
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 || DisplayConfigGetDeviceInfo(&mut target.header) != 0 {
                continue;
            }
            let name = text(&target.monitorFriendlyDeviceName);
            names.insert(text(&source.viewGdiDeviceName), if name.is_empty() { "Écran externe".to_string() } else { name });
        }
    }
    names
}

fn text(buffer: &[u16]) -> String {
    String::from_utf16_lossy(buffer.split(|c| *c == 0).next().unwrap_or_default())
}

/// Opens every external screen that has exactly one physical screen behind it.
fn open_all() -> Vec<Physical> {
    let names = external_names();
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        unsafe { (*(data.0 as *mut Vec<HMONITOR>)).push(monitor) };
        true.into()
    }
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut handles as *mut _ as isize));
    }
    let mut screens = Vec::new();
    for monitor in handles {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !unsafe { GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO) }.as_bool() {
            continue;
        }
        // A packed structure: its field is copied before it is read.
        let device = info.szDevice;
        let key = text(&device);
        let Some(name) = names.get(&key) else { continue };
        let mut count = 0u32;
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count) }.is_err() || count != 1 {
            continue;
        }
        let mut list = [PHYSICAL_MONITOR::default()];
        if unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, &mut list) }.is_err() {
            continue;
        }
        // A packed structure: its handle is copied before it is used.
        let handle = list[0].hPhysicalMonitor;
        if handle.is_invalid() {
            continue;
        }
        screens.push(Physical { key, name: name.clone(), handle });
    }
    screens
}
