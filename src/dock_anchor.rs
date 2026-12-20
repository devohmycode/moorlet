//! The dock anchored to the screen's bottom edge: a strip along that edge is held from the other
//! windows, as the bar holds the top one when it spans the screen; maximized windows stop above
//! it. The strip is held by a hidden window of its own: the dock's window, taller than the strip
//! (its icons grow above it), would otherwise be pushed out of the strip by Windows.

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP};
use windows::core::w;

thread_local! {
    /// The hidden window that holds the strip, and the strip it holds.
    static HOLDER: Cell<Option<(HWND, RECT)>> = const { Cell::new(None) };
}

/// Holds a strip `height` pixels tall along the bottom of `area` (a screen), above any app bar
/// already there (Windows' taskbar); returns the strip Windows grants.
pub fn hold(area: RECT, height: i32) -> Option<RECT> {
    let hwnd = match HOLDER.get() {
        Some((hwnd, _)) => hwnd,
        None => unsafe {
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), w!("Moorlet dock strip"), WS_POPUP, 0, 0, 0, 0, None, None, None, None).ok()?;
            let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() };
            if SHAppBarMessage(ABM_NEW, &mut data) == 0 {
                let _ = DestroyWindow(hwnd);
                return None;
            }
            hwnd
        },
    };
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, uEdge: ABE_BOTTOM, rc: area, ..Default::default() };
    data.rc.top = data.rc.bottom - height;
    unsafe {
        // Windows may move the strip up above other app bars; the height stays ours.
        SHAppBarMessage(ABM_QUERYPOS, &mut data);
        data.rc.top = data.rc.bottom - height;
        SHAppBarMessage(ABM_SETPOS, &mut data);
    }
    HOLDER.set(Some((hwnd, data.rc)));
    Some(data.rc)
}

/// Gives the strip back to Windows, if one is held.
pub fn release() {
    if let Some((hwnd, _)) = HOLDER.take() {
        let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() };
        unsafe {
            SHAppBarMessage(ABM_REMOVE, &mut data);
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// The height of the strip for a dock whose plate is `plate_h` tall with `below` pixels of its
/// window under it, standing `margin` above the screen's edge with `gap` free above it.
pub fn strip_height(plate_h: f32, below: f32, margin: f32, gap: f32) -> i32 {
    (margin + below + plate_h + gap).round() as i32
}

/// Where the dock's window goes in `strip`, `w` × `h` pixels, its bottom `margin` above the
/// strip's: centred along the strip.
pub fn place(strip: RECT, w: i32, h: i32, margin: i32) -> (i32, i32) {
    ((strip.left + strip.right) / 2 - w / 2, strip.bottom - margin - h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_places_the_dock_in_its_strip() {
        assert_eq!(strip_height(60.0, 10.0, 18.0, 8.0), 96);
        let strip = RECT { left: 0, top: 984, right: 1920, bottom: 1080 };
        assert_eq!(place(strip, 400, 200, 18), (760, 862));
    }
}
