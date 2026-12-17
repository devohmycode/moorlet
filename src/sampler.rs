//! The colour of a maximized window, for the menu bar to wear it.
//!
//! When the front window on the bar's display is maximized, the bar takes the colour of that
//! window's top edge (usually its title bar or tab strip), as Glassline's "Match the maximized
//! window's colour" does. The colour is read from the screen a few pixels below its top edge, at
//! points beside the bar (the bar itself covers the middle), and the median of each channel is kept
//! so that an icon or a tab under one point does not change it.

use windows::UI::Color;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{CLR_INVALID, GetDC, GetMonitorInfoW, GetPixel, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsZoomed};

/// Room left clear of the caption buttons (minimize, maximize, close) at the right of a window.
const CAPTION_BUTTONS: i32 = 160;

/// The colour of the maximized window in front on `bar`'s display, if there is one.
pub fn maximized_colour(bar: HWND) -> Option<Color> {
    unsafe {
        let monitor = MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST);
        let window = crate::running::front_window_on(monitor)?;
        if !IsZoomed(window).as_bool() {
            return None;
        }
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let screen = info.rcMonitor;
        let mut plate = RECT::default();
        GetWindowRect(bar, &mut plate).ok()?;

        let mut xs = Vec::new();
        let mut span = |from: i32, to: i32| {
            if to - from > 40 {
                for i in 0..5 {
                    xs.push(from + (to - from) * i / 4);
                }
            }
        };
        let full_width = plate.right - plate.left >= screen.right - screen.left - 4;
        let y = if full_width {
            // The bar spans the top and keeps that strip: maximized windows start just below it.
            span(screen.left + 16, screen.right - CAPTION_BUTTONS);
            plate.bottom + 3
        } else {
            // Points beside the floating bar on both sides, a few pixels below the screen's top edge.
            span(screen.left + 16, plate.left - 16);
            span(plate.right + 16, screen.right - CAPTION_BUTTONS);
            screen.top + 3
        };

        let dc = GetDC(None);
        let samples: Vec<u32> = xs.iter().map(|&x| GetPixel(dc, x, y).0).filter(|&c| c != CLR_INVALID).collect();
        ReleaseDC(None, dc);
        if samples.len() < 3 {
            return None;
        }
        // COLORREF is 0x00BBGGRR.
        let median = |shift: u32| {
            let mut channel: Vec<u8> = samples.iter().map(|c| (c >> shift) as u8).collect();
            channel.sort_unstable();
            channel[channel.len() / 2]
        };
        Some(Color { A: 255, R: median(0), G: median(8), B: median(16) })
    }
}

/// Whether text on `colour` reads better dark than light.
pub fn wants_dark_text(colour: Color) -> bool {
    let lin = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(colour.R) + 0.7152 * lin(colour.G) + 0.0722 * lin(colour.B) > 0.4
}
