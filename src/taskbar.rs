//! Windows' own taskbar, hidden while the dock stands in for it. Hiding it takes two steps: the
//! taskbar is set to hide by itself, so that Windows gives its strip back to maximized windows,
//! then its windows (the main screen's and the other screens') are hidden outright, so that it
//! no longer slides back when the pointer touches the screen's bottom edge. Explorer shows them
//! again now and then (the Windows key, a restart of Explorer): `enforce` hides them again.
//! Showing it gives back the hiding setting it had before.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABM_SETSTATE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, IsWindowVisible, RegisterWindowMessageW, SW_HIDE, SW_SHOWNA, ShowWindow};
use windows::core::w;

/// The taskbar hides by itself (`ABS_AUTOHIDE`).
const AUTOHIDE: u32 = 1;

/// Whether Moorlet keeps the taskbar hidden.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// The taskbar's state before Moorlet hid it, to give back (-1: none known).
static BEFORE: AtomicI64 = AtomicI64::new(-1);

/// The taskbar's windows: the main screen's first, then those of the other screens.
fn windows() -> Vec<HWND> {
    let mut found = Vec::new();
    if let Ok(main) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) } {
        found.push(main);
    }
    let mut after = None;
    while let Ok(next) = unsafe { FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), None) } {
        found.push(next);
        after = Some(next);
    }
    found
}

fn state(tray: HWND) -> u32 {
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: tray, ..Default::default() };
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) as u32 }
}

fn set_state(tray: HWND, state: u32) {
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: tray, lParam: LPARAM(state as isize), ..Default::default() };
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) };
}

/// The message Explorer sends every window when it starts again and builds a new taskbar.
pub fn created_message() -> u32 {
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

/// Hides the taskbar. `saved` is its state from before, kept from an earlier run that did not end
/// well; the state to keep for later is returned (none when there is no taskbar).
pub fn hide(saved: Option<u32>) -> Option<u32> {
    let found = windows();
    let main = *found.first()?;
    let before = saved.unwrap_or_else(|| state(main));
    BEFORE.store(before as i64, Ordering::SeqCst);
    HIDDEN.store(true, Ordering::SeqCst);
    if before & AUTOHIDE == 0 {
        set_state(main, before | AUTOHIDE);
    }
    for tray in found {
        unsafe {
            let _ = ShowWindow(tray, SW_HIDE);
        }
    }
    Some(before)
}

/// Hides again the taskbar's windows that Explorer showed, while Moorlet keeps it hidden; with
/// `setting`, also sets it again to hide by itself (after Explorer started again, or the user
/// changed it in Windows' settings). Cheap without `setting`: it can run many times a second.
pub fn enforce(setting: bool) {
    if !HIDDEN.load(Ordering::SeqCst) {
        return;
    }
    let found = windows();
    if setting
        && let Some(&main) = found.first()
    {
        let now = state(main);
        if now & AUTOHIDE == 0 {
            set_state(main, now | AUTOHIDE);
        }
    }
    for tray in found {
        unsafe {
            if IsWindowVisible(tray).as_bool() {
                let _ = ShowWindow(tray, SW_HIDE);
            }
        }
    }
}

/// Shows the taskbar again, with the hiding setting it had before Moorlet; `saved` stands in for
/// that setting when this run did not hide it. Safe to call when it is already shown.
pub fn show(saved: Option<u32>) {
    HIDDEN.store(false, Ordering::SeqCst);
    let before = match BEFORE.swap(-1, Ordering::SeqCst) {
        -1 => saved,
        known => Some(known as u32),
    };
    let found = windows();
    if let (Some(&main), Some(before)) = (found.first(), before) {
        set_state(main, before);
    }
    for tray in found {
        unsafe {
            let _ = ShowWindow(tray, SW_SHOWNA);
        }
    }
}

/// Shows the taskbar if Moorlet hid it; for an end that leaves no time for anything else (a
/// panic, the session closing).
pub fn restore_if_hidden() {
    if HIDDEN.load(Ordering::SeqCst) {
        show(None);
    }
}
