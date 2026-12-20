//! The Windows key pressed alone opens Moorlet's launcher rather than the Start menu (an option).
//!
//! A low-level keyboard hook watches the Windows keys. When one goes down and comes up with no
//! other key in between, a key no keyboard has (0xE8) is pressed while it is still held: Windows
//! then takes it for a combination and keeps the Start menu closed. The launcher is opened from
//! the window's own message loop, never from inside the hook, which must answer at once.
//! Combinations (Windows + D, Windows + E…) pass through untouched; Ctrl + Esc still opens Start.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_LWIN, VK_RWIN};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Sent to the window given to `set` when the Windows key was pressed alone.
pub const WM_WIN_ALONE: u32 = WM_APP + 0x52;

/// A virtual key no keyboard sends, pressed to keep the Start menu closed.
const DUMMY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

static HOOK: AtomicIsize = AtomicIsize::new(0);
static TARGET: AtomicIsize = AtomicIsize::new(0);
/// A Windows key is down, and whether another key went down since.
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
static OTHER: AtomicBool = AtomicBool::new(false);

/// Starts (`on`) or stops watching the Windows key; `target` hears of it pressed alone. Call from
/// the thread whose message loop runs, which the hook needs.
pub fn set(on: bool, target: HWND) {
    TARGET.store(target.0 as isize, Ordering::Relaxed);
    let installed = HOOK.load(Ordering::Relaxed);
    unsafe {
        if on && installed == 0 {
            if let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) {
                HOOK.store(hook.0 as isize, Ordering::Relaxed);
            }
        } else if !on && installed != 0 {
            let _ = UnhookWindowsHookEx(HHOOK(installed as *mut _));
            HOOK.store(0, Ordering::Relaxed);
            WIN_DOWN.store(false, Ordering::Relaxed);
        }
    }
}

fn is_win(vk: u32) -> bool {
    vk == VK_LWIN.0 as u32 || vk == VK_RWIN.0 as u32
}

/// What a key event does to the watch: whether it is the Windows key coming up alone.
fn step(vk: u32, down: bool) -> bool {
    if is_win(vk) {
        if down {
            // Held, the key repeats: only its first press starts the watch.
            if !WIN_DOWN.swap(true, Ordering::Relaxed) {
                OTHER.store(false, Ordering::Relaxed);
            }
            false
        } else {
            WIN_DOWN.swap(false, Ordering::Relaxed) && !OTHER.load(Ordering::Relaxed)
        }
    } else {
        if down && WIN_DOWN.load(Ordering::Relaxed) {
            OTHER.store(true, Ordering::Relaxed);
        }
        false
    }
}

extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let key = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            // What Moorlet or another program types is not the user's.
            if key.flags & LLKHF_INJECTED != LLKHF_INJECTED {
                let message = wparam.0 as u32;
                let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
                let up = message == WM_KEYUP || message == WM_SYSKEYUP;
                if (down || up) && step(key.vkCode, down) {
                    // The Windows key's release is held back and sent again after the dummy key,
                    // so that Windows sees them in that order.
                    let press = |vk: VIRTUAL_KEY, flags| INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } },
                    };
                    let win = VIRTUAL_KEY(key.vkCode as u16);
                    SendInput(&[press(DUMMY, Default::default()), press(DUMMY, KEYEVENTF_KEYUP), press(win, KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
                    let target = TARGET.load(Ordering::Relaxed);
                    if target != 0 {
                        let _ = PostMessageW(Some(HWND(target as *mut _)), WM_WIN_ALONE, WPARAM(0), LPARAM(0));
                    }
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: u32 = 0x44;

    #[test]
    fn the_windows_key_alone_is_told_apart_from_a_combination() {
        let win = VK_LWIN.0 as u32;
        // Alone, held long enough to repeat.
        assert!(!step(win, true));
        assert!(!step(win, true));
        assert!(step(win, false));
        // Windows + D.
        assert!(!step(win, true));
        assert!(!step(D, true));
        assert!(!step(D, false));
        assert!(!step(win, false));
        // Another key alone does nothing.
        assert!(!step(D, true));
        assert!(!step(D, false));
    }
}
