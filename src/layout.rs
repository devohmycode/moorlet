//! Places a window on a part of its screen: a half, a quarter, a third, the middle, or the whole.
//!
//! The part is taken from the screen's work area: without the taskbar, nor Moorlet's bar when it
//! spans the top (Windows keeps its strip), but up to the top when the bar floats. A window's visible frame is smaller than its rectangle by Windows' resize
//! borders, which are invisible: the rectangle is widened by them, so the frame fills the part.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsZoomed, SW_MAXIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow,
};

/// The parts offered, in the menu's order: (its name, a Fluent icon).
pub const ZONES: [(Zone, &str, char); 12] = [
    (Zone::Left, "Moitié gauche", '\u{E76B}'),
    (Zone::Right, "Moitié droite", '\u{E76C}'),
    (Zone::Top, "Moitié haute", '\u{E70E}'),
    (Zone::Bottom, "Moitié basse", '\u{E70D}'),
    (Zone::TopLeft, "Quart en haut à gauche", '\u{E744}'),
    (Zone::TopRight, "Quart en haut à droite", '\u{E744}'),
    (Zone::BottomLeft, "Quart en bas à gauche", '\u{E744}'),
    (Zone::BottomRight, "Quart en bas à droite", '\u{E744}'),
    (Zone::LeftThird, "Tiers gauche", '\u{E745}'),
    (Zone::CentreThird, "Tiers central", '\u{E745}'),
    (Zone::RightThird, "Tiers droit", '\u{E745}'),
    (Zone::Middle, "Au centre", '\u{E73F}'),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Zone {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    LeftThird,
    CentreThird,
    RightThird,
    /// Two thirds of the width and four fifths of the height, in the middle.
    Middle,
}

/// The part `zone` of `area`.
pub fn part(area: RECT, zone: Zone) -> RECT {
    let (w, h) = (area.right - area.left, area.bottom - area.top);
    // Left, top, right, bottom, as fractions of the area.
    let (l, t, r, b) = match zone {
        Zone::Left => (0.0, 0.0, 0.5, 1.0),
        Zone::Right => (0.5, 0.0, 1.0, 1.0),
        Zone::Top => (0.0, 0.0, 1.0, 0.5),
        Zone::Bottom => (0.0, 0.5, 1.0, 1.0),
        Zone::TopLeft => (0.0, 0.0, 0.5, 0.5),
        Zone::TopRight => (0.5, 0.0, 1.0, 0.5),
        Zone::BottomLeft => (0.0, 0.5, 0.5, 1.0),
        Zone::BottomRight => (0.5, 0.5, 1.0, 1.0),
        Zone::LeftThird => (0.0, 0.0, 1.0 / 3.0, 1.0),
        Zone::CentreThird => (1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0),
        Zone::RightThird => (2.0 / 3.0, 0.0, 1.0, 1.0),
        Zone::Middle => (1.0 / 6.0, 0.1, 5.0 / 6.0, 0.9),
    };
    let x = |f: f64| area.left + (w as f64 * f).round() as i32;
    let y = |f: f64| area.top + (h as f64 * f).round() as i32;
    RECT { left: x(l), top: y(t), right: x(r), bottom: y(b) }
}

/// Fills the screen with `window`, as its maximize button does.
pub fn maximize(window: HWND) {
    unsafe {
        let _ = ShowWindow(window, SW_MAXIMIZE);
    }
}

/// Places `window` on part `zone` of its screen's work area. A floating bar takes nothing from it:
/// windows reach the screen's top, under the bar, as maximized windows do.
pub fn place(window: HWND, zone: Zone) {
    unsafe {
        // A maximized window ignores a new place until it is restored.
        if IsZoomed(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let target = part(info.rcWork, zone);
        // The invisible borders: the rectangle less the visible frame, on each side.
        let mut outer = RECT::default();
        let mut frame = RECT::default();
        let (mut dl, mut dt, mut dr, mut db) = (0, 0, 0, 0);
        if GetWindowRect(window, &mut outer).is_ok()
            && DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, &mut frame as *mut RECT as *mut _, size_of::<RECT>() as u32).is_ok()
        {
            (dl, dt, dr, db) = (frame.left - outer.left, frame.top - outer.top, outer.right - frame.right, outer.bottom - frame.bottom);
        }
        let (left, top) = (target.left - dl, target.top - dt);
        let (width, height) = (target.right - target.left + dl + dr, target.bottom - target.top + dt + db);
        let _ = SetWindowPos(window, None, left, top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_the_area_into_parts() {
        let area = RECT { left: 0, top: 40, right: 1920, bottom: 1080 };
        assert_eq!(part(area, Zone::Left), RECT { left: 0, top: 40, right: 960, bottom: 1080 });
        assert_eq!(part(area, Zone::BottomRight), RECT { left: 960, top: 560, right: 1920, bottom: 1080 });
        assert_eq!(part(area, Zone::CentreThird), RECT { left: 640, top: 40, right: 1280, bottom: 1080 });
        let middle = part(area, Zone::Middle);
        assert_eq!((middle.left, middle.right), (320, 1600));
        assert_eq!(middle.top - area.top, area.bottom - middle.bottom);
    }
}
