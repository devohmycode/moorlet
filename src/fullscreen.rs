//! Notices when a window in front covers a whole screen (a game, a video, F11 in a browser), so
//! the bar and the dock can get out of its way.

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsZoomed};

thread_local! {
    /// The screen a window in front covers whole, as `HMONITOR.0 as isize`; none when there is none.
    static COVERED: Cell<Option<isize>> = const { Cell::new(None) };
}

/// Looks again at the window in front (call it on the interface thread, a few times a second).
pub fn update() {
    let front = unsafe { GetForegroundWindow() };
    if front.0.is_null() {
        COVERED.set(None);
        return;
    }
    // A click on the dock or the bar must not make them appear or disappear.
    let mut process = 0u32;
    unsafe { GetWindowThreadProcessId(front, Some(&mut process)) };
    if process == unsafe { GetCurrentProcessId() } {
        return;
    }
    let mut class = [0u16; 64];
    let len = unsafe { GetClassNameW(front, &mut class) }.max(0) as usize;
    if ["Progman", "WorkerW"].contains(&String::from_utf16_lossy(&class[..len]).as_str()) {
        COVERED.set(None);
        return;
    }
    // A merely maximized window never counts: with the taskbar hidden it nearly fills the screen.
    if unsafe { IsZoomed(front) }.as_bool() {
        COVERED.set(None);
        return;
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(front, &mut rect) }.is_err() {
        COVERED.set(None);
        return;
    }
    let monitor = unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        COVERED.set(None);
        return;
    }
    COVERED.set(covers(rect, info.rcMonitor).then_some(monitor.0 as isize));
}

/// Whether the window in front covers the whole screen `hwnd` is on.
pub fn on(hwnd: HWND) -> bool {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    COVERED.get() == Some(monitor.0 as isize)
}

/// Whether `window` covers all of `screen`.
fn covers(window: RECT, screen: RECT) -> bool {
    window.left <= screen.left && window.top <= screen.top && window.right >= screen.right && window.bottom >= screen.bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };

    #[test]
    fn a_window_equal_to_the_screen_covers_it() {
        assert!(covers(SCREEN, SCREEN));
    }

    #[test]
    fn a_window_spilling_over_the_screen_covers_it() {
        assert!(covers(RECT { left: -8, top: -8, right: 1928, bottom: 1088 }, SCREEN));
    }

    #[test]
    fn a_window_one_line_short_does_not_cover_it() {
        assert!(!covers(RECT { bottom: SCREEN.bottom - 1, ..SCREEN }, SCREEN));
    }

    #[test]
    fn a_window_on_another_screen_does_not_cover_it() {
        assert!(!covers(RECT { left: 1920, top: 0, right: 3840, bottom: 1080 }, SCREEN));
    }
}
