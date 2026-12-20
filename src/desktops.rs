//! Windows' virtual desktops, as the bar shows them: one chip per desktop, the one in front
//! highlighted.
//!
//! The list comes from the registry: the public `IVirtualDesktopManager` can neither list the
//! desktops nor switch between them, and the interface that can is undocumented and changes from
//! one Windows version to the next. For the same reason, switching presses Ctrl + Windows + the
//! arrow keys, as the user would. The list is `VirtualDesktopIDs` alone: the `Desktops` subkeys
//! can outlive their desktop, so they only give the names.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LEFT, VK_LWIN, VK_RIGHT};
use windows::Win32::UI::WindowsAndMessaging::WHEEL_DELTA;
use windows::core::*;

const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops";

/// What the bar shows of Windows' virtual desktops.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desktops {
    /// Each desktop's name as the user set it in Windows; empty when it has none.
    pub names: Vec<String>,
    /// The desktop in front, by its index in `names`; none when Windows does not say.
    pub current: Option<usize>,
}

/// A switch is under way: the requests that come meanwhile are ignored.
static BUSY: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The wheel's movement not yet worth a desktop (see `wheel`).
    static WHEEL: Cell<i32> = const { Cell::new(0) };
}

/// Cuts a list of identifiers, 16 bytes each; a rest shorter than that is ignored.
fn ids(bytes: &[u8]) -> Vec<[u8; 16]> {
    bytes.as_chunks::<16>().0.to_vec()
}

/// The name of a desktop's registry subkey: its identifier as a GUID, in braces and capitals.
/// The first three fields are little-endian in memory, the last eight bytes are as they are.
fn key_name(id: &[u8; 16]) -> String {
    let d1 = u32::from_le_bytes([id[0], id[1], id[2], id[3]]);
    let d2 = u16::from_le_bytes([id[4], id[5]]);
    let d3 = u16::from_le_bytes([id[6], id[7]]);
    format!("{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}", id[8], id[9], id[10], id[11], id[12], id[13], id[14], id[15])
}

/// Adds the wheel's `delta` to what it had accumulated and returns what is left and the step to
/// take: -1 (the desktop before) once a notch forward is reached, +1 (the one after) once a
/// notch back is, 0 otherwise. A touchpad sends small deltas: without the sum, it would run
/// through the desktops.
fn wheel(acc: i32, delta: i32) -> (i32, i32) {
    let total = acc + delta;
    let notch = WHEEL_DELTA as i32;
    if total >= notch {
        (0, -1)
    } else if total <= -notch {
        (0, 1)
    } else {
        (total, 0)
    }
}

/// The chip's text: the desktop's number, followed by its name when it is the one in front and
/// has one (cut to 16 characters).
pub(crate) fn label(index: usize, name: &str, current: bool) -> String {
    if !current || name.is_empty() {
        return (index + 1).to_string();
    }
    let mut chars = name.chars();
    let short: String = chars.by_ref().take(16).collect();
    let cut = if chars.next().is_some() { "…" } else { "" };
    format!("{} · {short}{cut}", index + 1)
}

unsafe fn binary_value(subkey: &HSTRING, value: PCWSTR) -> Option<Vec<u8>> {
    unsafe {
        let mut bytes = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, subkey, value, RRF_RT_REG_BINARY, None, None, Some(&mut bytes)) != ERROR_SUCCESS || bytes == 0 {
            return None;
        }
        let mut buffer = vec![0u8; bytes as usize];
        if RegGetValueW(HKEY_CURRENT_USER, subkey, value, RRF_RT_REG_BINARY, None, Some(buffer.as_mut_ptr() as *mut _), Some(&mut bytes)) != ERROR_SUCCESS {
            return None;
        }
        buffer.truncate(bytes as usize);
        Some(buffer)
    }
}

unsafe fn string_value(subkey: &HSTRING, value: PCWSTR) -> Option<String> {
    unsafe {
        let mut bytes = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, subkey, value, RRF_RT_REG_SZ, None, None, Some(&mut bytes)) != ERROR_SUCCESS || bytes == 0 {
            return None;
        }
        let mut data = vec![0u16; (bytes as usize).div_ceil(2)];
        if RegGetValueW(HKEY_CURRENT_USER, subkey, value, RRF_RT_REG_SZ, None, Some(data.as_mut_ptr() as *mut _), Some(&mut bytes)) != ERROR_SUCCESS {
            return None;
        }
        let len = data.iter().position(|&c| c == 0).unwrap_or(data.len());
        Some(String::from_utf16_lossy(&data[..len]))
    }
}

/// Reads the desktops from the registry (never writes to it). Without a list, Windows has never
/// had a second desktop: the result is empty.
pub fn read() -> Desktops {
    let root = HSTRING::from(KEY);
    let Some(list) = (unsafe { binary_value(&root, w!("VirtualDesktopIDs")) }) else { return Desktops::default() };
    let list = ids(&list);
    let current = unsafe { binary_value(&root, w!("CurrentVirtualDesktop")) }
        .and_then(|bytes| ids(&bytes).first().copied())
        .and_then(|id| list.iter().position(|other| *other == id));
    let names = list
        .iter()
        .map(|id| {
            let subkey = HSTRING::from(format!("{KEY}\\Desktops\\{}", key_name(id)));
            unsafe { string_value(&subkey, w!("Name")) }.unwrap_or_default()
        })
        .collect();
    Desktops { names, current }
}

fn key_input(vk: VIRTUAL_KEY, up: bool, extended: bool) -> INPUT {
    let mut flags = if up { KEYEVENTF_KEYUP } else { Default::default() };
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } } }
}

fn send(input: INPUT) {
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

/// Goes to the desktop `target` (its index), by pressing Ctrl + Windows + the arrow as many times
/// as there are desktops to cross. Does nothing when Windows does not say which desktop is in
/// front, when `target` is not a desktop or is the one in front, or while a switch is under way.
pub fn go_to(target: usize) {
    let now = read();
    let Some(current) = now.current else { return };
    if target >= now.names.len() || target == current || BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let arrow = if target > current { VK_RIGHT } else { VK_LEFT };
    let times = target.abs_diff(current);
    std::thread::spawn(move || {
        send(key_input(VK_CONTROL, false, false));
        send(key_input(VK_LWIN, false, false));
        for _ in 0..times {
            send(key_input(arrow, false, true));
            send(key_input(arrow, true, true));
            std::thread::sleep(Duration::from_millis(150));
        }
        // The keys go up whatever happened above, so that none stays pressed.
        send(key_input(VK_LWIN, true, false));
        send(key_input(VK_CONTROL, true, false));
        // Windows' animation ends.
        std::thread::sleep(Duration::from_millis(250));
        BUSY.store(false, Ordering::Release);
    });
}

/// Goes `by` desktops further (negative: back), stopping at the first and the last: Windows does
/// not wrap around either.
pub fn step(by: i32) {
    let now = read();
    let Some(current) = now.current else { return };
    let last = now.names.len().saturating_sub(1) as i32;
    go_to((current as i32 + by).clamp(0, last) as usize);
}

/// The wheel turned over the desktops by `delta` (Windows' units, 120 a notch, positive forward).
pub fn on_wheel(delta: i16) {
    let step_by = WHEEL.with(|acc| {
        let (rest, by) = wheel(acc.get(), delta as i32);
        acc.set(rest);
        by
    });
    if step_by != 0 {
        step(step_by);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_the_identifiers() {
        let mut bytes: Vec<u8> = (0..32).collect();
        let two = ids(&bytes);
        assert_eq!(two.len(), 2);
        assert_eq!(two[0][0], 0);
        assert_eq!(two[1][0], 16);
        bytes.push(99);
        assert_eq!(ids(&bytes).len(), 2);
        assert!(ids(&[]).is_empty());
    }

    #[test]
    fn names_the_subkey_of_a_desktop() {
        let id = [0x64, 0x7C, 0x61, 0x08, 0xE1, 0x96, 0x1F, 0x4A, 0x9E, 0x6D, 0x9E, 0xB6, 0xC5, 0x3D, 0xBF, 0x22];
        assert_eq!(key_name(&id), "{08617C64-96E1-4A1F-9E6D-9EB6C53DBF22}");
    }

    #[test]
    fn sums_the_wheel_to_a_notch() {
        assert_eq!(wheel(0, 120), (0, -1));
        assert_eq!(wheel(0, -120), (0, 1));
        assert_eq!(wheel(0, 40), (40, 0));
        let mut acc = 0;
        let mut steps = Vec::new();
        for _ in 0..4 {
            let (rest, by) = wheel(acc, -30);
            acc = rest;
            steps.push(by);
        }
        assert_eq!(steps, [0, 0, 0, 1]);
    }

    #[test]
    fn labels_the_chips() {
        assert_eq!(label(1, "", true), "2");
        assert_eq!(label(1, "Travail", false), "2");
        assert_eq!(label(1, "Travail", true), "2 · Travail");
        let long = "a".repeat(30);
        assert_eq!(label(0, &long, true), format!("1 · {}…", "a".repeat(16)));
    }

    #[test]
    #[ignore = "reads the registry of this PC"]
    fn reads_the_desktops() {
        let desktops = read();
        println!("{desktops:?}");
        assert!(desktops.current.is_none_or(|i| i < desktops.names.len()));
    }
}
