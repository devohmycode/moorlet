//! Which screens the bar is on: the main one, one the user chose, or every screen, where the
//! others carry either a copy of it or a bar of their own.
//!
//! The main bar is the one Moorlet always had (`App::surfaces[BAR]`), on the main screen or the
//! screen chosen. With every screen, each other screen gets an extra bar: a window of its own
//! with its own content, painted from the main bar's status. A copy shows the same; a bar of its
//! own names the application in front on its screen, and leaves the notification area to the
//! main screen's bar, as Windows' taskbars do. Extra bars take clicks, hover and menus; moving,
//! stretching and reordering stay on the main bar, whose width they follow.

use windows::UI::Color;
use windows::UI::Composition::{CompositionDrawingSurface, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::UI::Shell::{ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, MONITORINFOF_PRIMARY};
use windows::core::BOOL;
use windows_numerics::{Vector2, Vector3};

use crate::{App, Surface, bar};

/// Where the bar goes, as kept in `Settings::bar_screens`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// The main screen only.
    Primary,
    /// The screen the user chose (`Settings::bar_screen`), else the main one.
    Chosen,
    /// Every screen, the others with a copy of the main bar.
    Copy,
    /// Every screen, each bar naming the application in front on its own screen.
    Each,
}

impl Mode {
    pub fn of(key: &str) -> Mode {
        match key {
            "chosen" => Mode::Chosen,
            "copy" => Mode::Copy,
            "each" => Mode::Each,
            _ => Mode::Primary,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Mode::Primary => "primary",
            Mode::Chosen => "chosen",
            Mode::Copy => "copy",
            Mode::Each => "each",
        }
    }

    fn everywhere(self) -> bool {
        matches!(self, Mode::Copy | Mode::Each)
    }
}

/// A screen: its handle, its device name (`\\.\DISPLAY2`), its whole area and its work area, and
/// whether it is the main one.
#[derive(Clone, Debug)]
pub struct Screen {
    pub monitor: HMONITOR,
    pub device: String,
    pub area: RECT,
    pub work: RECT,
    pub primary: bool,
}

/// The screens, the main one first, then from left to right.
pub fn screens() -> Vec<Screen> {
    unsafe extern "system" fn found(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        let list = unsafe { &mut *(list.0 as *mut Vec<HMONITOR>) };
        list.push(monitor);
        BOOL(1)
    }
    let mut monitors: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(found), LPARAM(&mut monitors as *mut _ as isize));
    }
    let mut list: Vec<Screen> = monitors
        .into_iter()
        .filter_map(|monitor| {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            unsafe { GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO).ok().ok()? };
            let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
            Some(Screen {
                monitor,
                device: String::from_utf16_lossy(&info.szDevice[..len]),
                area: info.monitorInfo.rcMonitor,
                work: info.monitorInfo.rcWork,
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            })
        })
        .collect();
    list.sort_by_key(|s| (!s.primary, s.area.left, s.area.top));
    list
}

/// The main bar's screen.
pub fn main_screen(settings: &crate::settings::Settings) -> Screen {
    let all = screens();
    let chosen = (Mode::of(&settings.bar_screens) == Mode::Chosen)
        .then(|| settings.bar_screen.as_ref().and_then(|d| all.iter().find(|s| &s.device == d)))
        .flatten();
    match chosen.or_else(|| all.iter().find(|s| s.primary)).or(all.first()) {
        Some(screen) => screen.clone(),
        None => {
            // No screen listed: the main one, as Windows names it.
            let monitor = unsafe { MonitorFromPoint(Default::default(), MONITOR_DEFAULTTOPRIMARY) };
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
            Screen { monitor, device: String::new(), area: info.rcMonitor, work: info.rcWork, primary: true }
        }
    }
}

/// Registers `hwnd` as an app bar (once, `registered` says whether it is) and asks Windows for a
/// strip `height` tall along the top of `screen`; returns the strip Windows grants.
pub fn claim_strip(hwnd: HWND, registered: &mut bool, area: RECT, height: i32) -> Option<RECT> {
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, uCallbackMessage: crate::APPBAR_MESSAGE, ..Default::default() };
    unsafe {
        if !*registered {
            if SHAppBarMessage(ABM_NEW, &mut data) == 0 {
                return None;
            }
            *registered = true;
        }
        data.uEdge = ABE_TOP;
        data.rc = area;
        data.rc.bottom = data.rc.top + height;
        // Windows may move the strip down below other app bars; the height stays ours.
        SHAppBarMessage(ABM_QUERYPOS, &mut data);
        data.rc.bottom = data.rc.top + height;
        SHAppBarMessage(ABM_SETPOS, &mut data);
    }
    crate::CLAIMED.set(Some(std::time::Instant::now()));
    STRIPS.with(|s| s.borrow_mut().insert(hwnd.0 as isize, data.rc));
    Some(data.rc)
}

thread_local! {
    /// The strip each bar holds, by window: the bar stays on it.
    static STRIPS: std::cell::RefCell<std::collections::HashMap<isize, RECT>> = Default::default();
}

/// A bar that holds a strip is about to move: it stays on its strip. Windows pushes windows out
/// of the strips app bars hold, the bar's own included, each time the work area changes.
pub fn keep_on_strip(hwnd: HWND, lparam: windows::Win32::Foundation::LPARAM) {
    use windows::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, WINDOWPOS};
    let Some(strip) = STRIPS.with(|s| s.borrow().get(&(hwnd.0 as isize)).copied()) else { return };
    let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
    if !pos.flags.contains(SWP_NOMOVE) {
        pos.x = strip.left;
        pos.y = strip.top;
    }
}

/// Gives the strip of `hwnd` back to Windows, if it holds one.
pub fn release_strip(hwnd: HWND, registered: &mut bool) {
    if *registered {
        let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() };
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
        *registered = false;
    }
    STRIPS.with(|s| s.borrow_mut().remove(&(hwnd.0 as isize)));
}

/// A bar on another screen than the main bar's.
pub struct ExtraBar {
    pub surface: Surface,
    drawing: CompositionDrawingSurface,
    content: SpriteVisual,
    pub monitor: HMONITOR,
    /// Its screen's device name, which keeps its own bar's settings.
    pub device: String,
    pub cells: Vec<bar::Cell>,
    pub status: bar::Status,
    pub hover: Option<bar::Item>,
    /// The notification-area icons over its cells (a copy's only).
    tray_visuals: Vec<SpriteVisual>,
    appbar: bool,
    /// The colour of the maximized window in front on its screen, which it wears.
    matched: Option<Color>,
    /// The application in front on its screen, as (key, dock item), and its window.
    pub front: Option<(String, String)>,
    pub front_window: HWND,
}

/// The extra bar whose window is `hwnd`.
pub fn find(app: &App, hwnd: HWND) -> Option<usize> {
    app.extra_bars.iter().position(|b| b.surface.hwnd == hwnd)
}

/// Puts an extra bar on every other screen when the mode wants one there, places each like the
/// main bar (full width, or floating as wide as it), and removes those no longer wanted.
pub fn arrange(app: &mut App) -> windows::core::Result<()> {
    let mode = Mode::of(&app.settings.bar_screens);
    let main = main_screen(&app.settings).monitor;
    let wanted: Vec<Screen> = if mode.everywhere() { screens().into_iter().filter(|s| s.monitor != main).collect() } else { Vec::new() };
    // Those whose screen is gone, or no longer wanted.
    let mut kept = Vec::new();
    for mut extra in app.extra_bars.drain(..) {
        if wanted.iter().any(|s| s.monitor == extra.monitor) {
            kept.push(extra);
        } else {
            release_strip(extra.surface.hwnd, &mut extra.appbar);
            unsafe {
                let _ = DestroyWindow(extra.surface.hwnd);
                let _ = DestroyWindow(extra.surface.shadow.hwnd);
            }
        }
    }
    app.extra_bars = kept;
    // A bar of its own on each screen: each screen keeps a whole setting of its own from now on,
    // taken from the main bar's as it is, so that changing the main bar leaves the others alone.
    if mode == Mode::Each {
        let main_full = app.settings.bar_full_width;
        let mut added = false;
        for screen in &wanted {
            let _ = crate::parts_mut(&mut app.settings, Some(&screen.device));
            if let Some(own) = app.settings.screen_bars.get_mut(&screen.device)
                && own.full_width.is_none()
            {
                own.full_width = Some(main_full);
                added = true;
            }
        }
        if added {
            crate::settings::save(&app.settings);
        }
    }
    let (main_w, main_h) = window_size(&app.surfaces[crate::BAR]);
    for screen in &wanted {
        let index = match find_monitor(app, screen.monitor) {
            Some(i) => i,
            None => {
                let (w, h) = (main_w.max(1.0), main_h.max(1.0));
                let rect = (screen.work.left, screen.work.top, w as i32, h as i32);
                let radius = app.surfaces[crate::BAR].radius.get();
                let surface =
                    crate::create_surface(&app.compositor, crate::PLATE_CLASS, windows::core::w!("Moorlet bar"), rect, (0.0, 0.0, w, h), radius, app.scale, 1.0, true)?;
                let drawing = app.painter.surface(w, h)?;
                let content = app.compositor.CreateSpriteVisual()?;
                content.SetSize(Vector2 { X: w, Y: h })?;
                content.SetBrush(&app.compositor.CreateSurfaceBrushWithSurface(&drawing)?)?;
                surface.root.Children()?.InsertAtTop(&content)?;
                app.extra_bars.push(ExtraBar {
                    surface,
                    drawing,
                    content,
                    monitor: screen.monitor,
                    device: screen.device.clone(),
                    cells: Vec::new(),
                    status: bar::Status::default(),
                    hover: None,
                    tray_visuals: Vec::new(),
                    appbar: false,
                    matched: None,
                    front: None,
                    front_window: HWND::default(),
                });
                app.extra_bars.len() - 1
            }
        };
        place(app, index, screen, main_w as i32, main_h as i32)?;
    }
    set_tray(app)?;
    for extra in &app.extra_bars {
        crate::dress(app, &extra.surface)?;
    }
    refresh(app, true);
    Ok(())
}

fn find_monitor(app: &App, monitor: HMONITOR) -> Option<usize> {
    app.extra_bars.iter().position(|b| b.monitor == monitor)
}

/// Places extra bar `i` on `screen`: along its whole top edge (holding the strip), or floating as
/// wide as the main bar, centred below the edge.
fn place(app: &mut App, i: usize, screen: &Screen, _width: i32, height: i32) -> windows::core::Result<()> {
    let full = full_width_of(app, app.extra_bars[i].surface.hwnd);
    let radius = if full { 0.0 } else { (12.0 * app.scale).round() };
    // Floating, it is as wide as the main bar floats.
    let width = (app.settings.bar_width.map_or(crate::BAR_WIDTH, |w| w as f32) * app.scale).round() as i32;
    unfold_now(app, app.extra_bars[i].surface.hwnd);
    let hides = app.settings.bar_autohide;
    let extra = &mut app.extra_bars[i];
    let (x, y, w, h) = if full && hides {
        // Hiding by itself, it leaves the strip to the windows, as Windows' taskbar does.
        release_strip(extra.surface.hwnd, &mut extra.appbar);
        (screen.area.left, screen.area.top, screen.area.right - screen.area.left, height)
    } else if full {
        let strip = claim_strip(extra.surface.hwnd, &mut extra.appbar, screen.area, height).unwrap_or(screen.area);
        (strip.left, strip.top, strip.right - strip.left, height)
    } else {
        release_strip(extra.surface.hwnd, &mut extra.appbar);
        let margin = (14.0 * app.scale).round() as i32;
        let w = width.min(screen.work.right - screen.work.left - 2 * margin).max(1);
        ((screen.work.left + screen.work.right) / 2 - w / 2, screen.work.top + margin, w, height)
    };
    extra.surface.place_window(x, y, w, h, radius, true)?;
    let drawing = app.painter.surface(w as f32, h as f32)?;
    extra.content.SetSize(Vector2 { X: w as f32, Y: h as f32 })?;
    extra.content.SetBrush(&app.compositor.CreateSurfaceBrushWithSurface(&drawing)?)?;
    extra.drawing = drawing;
    repaint(app, i);
    Ok(())
}

/// Whether bar `hwnd` spans its screen's width: the main bar's choice, which another screen's
/// own bar may change for itself.
pub fn full_width_of(app: &App, hwnd: HWND) -> bool {
    let main = app.settings.bar_full_width;
    if Mode::of(&app.settings.bar_screens) != Mode::Each {
        return main;
    }
    find(app, hwnd)
        .and_then(|i| app.settings.screen_bars.get(&app.extra_bars[i].device))
        .and_then(|own| own.full_width)
        .unwrap_or(main)
}

/// Gives the other screens' bars the main bar's notification-area icons (the same pictures);
/// each shows them where its cells are, if it shows the notification area.
pub fn set_tray(app: &mut App) -> windows::core::Result<()> {
    let brushes: Vec<_> = app.tray_visuals.iter().filter_map(|v| v.Brush().ok()).collect();
    for extra in &mut app.extra_bars {
        let children = extra.surface.root.Children()?;
        for visual in extra.tray_visuals.drain(..) {
            children.Remove(&visual)?;
        }
        for brush in &brushes {
            let visual = app.compositor.CreateSpriteVisual()?;
            visual.SetBrush(brush)?;
            children.InsertAtTop(&visual)?;
            extra.tray_visuals.push(visual);
        }
    }
    Ok(())
}

/// Brings each extra bar's status in line with the main bar's, and redraws those that changed
/// (all of them when `force`).
pub fn refresh(app: &mut App, force: bool) {
    let each = Mode::of(&app.settings.bar_screens) == Mode::Each;
    for i in 0..app.extra_bars.len() {
        let mut status = app.bar_status.clone();
        let monitor = app.extra_bars[i].monitor;
        if each {
            // Its own parts, from everything read; the application in front on its screen.
            status = app.bar_raw.clone();
            let (hidden, _) = crate::parts_of(&app.settings, Some(&app.extra_bars[i].device));
            status.hide(&hidden);
            status.apply_thresholds(&app.settings.bar_thresholds);
            let window = crate::running::front_window_on(monitor).unwrap_or_default();
            let front = crate::running::app_of(window);
            status.app = match &front {
                Some((_, item)) => app.name_cache.entry(item.to_lowercase()).or_insert_with(|| crate::apps::display_name(item)).clone(),
                None => "Bureau".to_string(),
            };
            app.extra_bars[i].front = front;
            app.extra_bars[i].front_window = window;
        } else {
            app.extra_bars[i].front = app.front_app.clone();
            app.extra_bars[i].front_window = crate::running::foreground();
        }
        let matched = crate::sampler::maximized_colour(app.extra_bars[i].surface.hwnd);
        let recolour = matched != app.extra_bars[i].matched;
        if recolour {
            app.extra_bars[i].matched = matched;
            let _ = crate::tint_bar(app, &app.extra_bars[i].surface, matched, true);
        }
        if force || recolour || status != app.extra_bars[i].status {
            app.extra_bars[i].status = status;
            repaint(app, i);
        }
    }
}

/// The colour each extra bar wears, for `apply_look`.
pub fn retint(app: &App, animate: bool) {
    for extra in &app.extra_bars {
        if extra.matched.is_some() {
            let _ = crate::tint_bar(app, &extra.surface, extra.matched, animate);
        }
    }
}

/// Draws extra bar `i` again, and sets its notification-area icons on their cells.
pub fn repaint(app: &mut App, i: usize) {
    let extra = &app.extra_bars[i];
    let (w, h) = window_size(&extra.surface);
    let dark_text = match extra.matched {
        Some(colour) => crate::sampler::wants_dark_text(colour),
        None => !app.dark,
    };
    let ink = if dark_text { crate::DARK_INK } else { crate::LIGHT_INK };
    let order = if Mode::of(&app.settings.bar_screens) == Mode::Each { crate::parts_of(&app.settings, Some(&extra.device)).1 } else { app.settings.bar_order.clone() };
    let gaps = if Mode::of(&app.settings.bar_screens) == Mode::Each { crate::gaps_of(&app.settings, Some(&extra.device)) } else { app.settings.bar_gaps.clone() };
    let cells = match bar::paint(&app.painter, &extra.drawing, w, h, app.scale, &extra.status, ink, extra.hover, &order, &gaps) {
        Ok(cells) => cells,
        Err(e) => {
            eprintln!("bar: {e}");
            return;
        }
    };
    let size = (18.0 * app.scale).round();
    for (t, visual) in extra.tray_visuals.iter().enumerate() {
        match cells.iter().find(|c| c.item == bar::Item::Tray(t)) {
            Some(cell) => {
                let x = cell.left + (cell.right - cell.left - size) / 2.0;
                let _ = visual.SetSize(Vector2 { X: size, Y: size });
                let _ = visual.SetOffset(Vector3 { X: x.round(), Y: ((h - size) / 2.0).round(), Z: 0.0 });
                let _ = visual.SetOpacity(1.0);
            }
            None => {
                let _ = visual.SetOpacity(0.0);
            }
        }
    }
    app.extra_bars[i].cells = cells;
}

/// The size of a bar's window, which its content fills (its plate is narrower while folded).
pub fn window_size(surface: &Surface) -> (f32, f32) {
    let mut rect = RECT::default();
    match unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(surface.hwnd, &mut rect) } {
        Ok(()) if rect.right > 0 => (rect.right as f32, rect.bottom as f32),
        _ => {
            let (_, _, w, h) = surface.plate.get();
            (w, h)
        }
    }
}

/// Gives every strip back to Windows (at the end).
pub fn release_all(app: &mut App) {
    for extra in &mut app.extra_bars {
        release_strip(extra.surface.hwnd, &mut extra.appbar);
    }
}

/// The bar turned off: every bar out of sight, the strips they held given back to the windows.
pub fn turn_off(app: &mut App) {
    crate::remove_appbar(app);
    release_all(app);
    for surface in std::iter::once(&app.surfaces[crate::BAR]).chain(app.extra_bars.iter().map(|b| &b.surface)) {
        surface.hidden.set(true);
        crate::hide_windows(surface);
    }
}

/// The bar turned on again: every bar shown as it stood, before it is placed anew.
pub fn turn_on(app: &App) -> windows::core::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos};
    for surface in std::iter::once(&app.surfaces[crate::BAR]).chain(app.extra_bars.iter().map(|b| &b.surface)) {
        if !surface.hidden.replace(false) {
            continue;
        }
        surface.root.SetOffset(Vector3 { X: 0.0, Y: 0.0, Z: 0.0 })?;
        surface.root.SetScale(Vector3 { X: 1.0, Y: 1.0, Z: 1.0 })?;
        surface.root.SetOpacity(1.0)?;
        surface.shadow.root.SetOpacity(1.0)?;
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(surface.shadow.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags)?;
            SetWindowPos(surface.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags)?;
        }
        surface.sync_shadow()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_mode_by_its_key() {
        for mode in [Mode::Primary, Mode::Chosen, Mode::Copy, Mode::Each] {
            assert_eq!(Mode::of(mode.key()), mode);
        }
        assert_eq!(Mode::of(""), Mode::Primary);
        assert!(Mode::Each.everywhere() && !Mode::Chosen.everywhere());
    }
}

/// How long the floating bar stays after the pointer leaves it, before it hides or folds.
fn linger(app: &App) -> std::time::Duration {
    std::time::Duration::from_millis(app.settings.bar_hide_delay.min(crate::settings::HIDE_DELAY_MAX) as u64)
}
/// How long it takes to hide or come back.
const HIDE_MS: u64 = 220;
/// Within this of the screen's top edge (pixels at 100 %), the bar counts as against it: it slides
/// up out of the screen, and comes back when the pointer touches the edge above it.
const NEAR_TOP: f32 = 32.0;

thread_local! {
    /// When the pointer left each bar (by window), while it lingers.
    static LEFT: std::cell::RefCell<std::collections::HashMap<isize, std::time::Instant>> = Default::default();
    /// When each hidden bar (by window) was hidden.
    static HIDDEN_AT: std::cell::RefCell<std::collections::HashMap<isize, std::time::Instant>> = Default::default();
}

/// Hides the floating bars the pointer has left, and brings one back when the pointer comes to
/// it: to the screen's top edge above it when it sits against that edge, else to where it is.
/// Call often (every 100 ms). Only a full-width bar hides (a floating one folds instead): without
/// the option, or floating, they stay shown.
pub fn autohide_tick(app: &App) {
    // Turned off, the bars stay out of sight.
    if !app.settings.bar_enabled {
        return;
    }
    let wanted = app.settings.bar_autohide;
    let mut at = windows::Win32::Foundation::POINT::default();
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut at) }.is_err() {
        return;
    }
    let busy = crate::panel::is_open() || crate::bar_busy();
    for (main, surface) in std::iter::once((true, &app.surfaces[crate::BAR])).chain(app.extra_bars.iter().map(|b| (false, &b.surface))) {
        // A window in front covers this bar's screen: out of its way, whatever the pointer does.
        if crate::fullscreen::on(surface.hwnd) {
            let _ = hide(app, surface, false, 0);
            continue;
        }
        // A floating bar stays shown: it folds instead.
        let on = wanted && full_width_of(app, surface.hwnd);
        if !on {
            if surface.hidden.get() {
                let _ = show(app, surface);
            }
            continue;
        }
        let mut rect = RECT::default();
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(surface.hwnd, &mut rect) }.is_err() {
            continue;
        }
        let screen = monitor_area(surface.hwnd);
        let against_top = (rect.top - screen.top) as f32 <= NEAR_TOP * app.scale;
        let margin = (6.0 * app.scale).round() as i32;
        let inside = at.x >= rect.left - margin && at.x < rect.right + margin && at.y >= rect.top - margin && at.y < rect.bottom + margin;
        let key = surface.hwnd.0 as isize;
        if surface.hidden.get() {
            // Placed again meanwhile (a screen changed), it would show unseen and catch clicks.
            let gone = HIDDEN_AT.with(|h| h.borrow().get(&key).is_some_and(|t| t.elapsed().as_millis() as u64 > HIDE_MS + 200));
            if gone && unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(surface.hwnd) }.as_bool() {
                crate::hide_windows(surface);
            }
            let called = if against_top { at.y <= screen.top + 1 && at.x >= rect.left && at.x < rect.right } else { inside };
            if called {
                let _ = show(app, surface);
            }
        } else if inside || (busy && main) || crate::panel::is_open() {
            LEFT.with(|l| l.borrow_mut().remove(&key));
        } else {
            let since = LEFT.with(|l| *l.borrow_mut().entry(key).or_insert_with(std::time::Instant::now));
            if since.elapsed() >= linger(app) {
                LEFT.with(|l| l.borrow_mut().remove(&key));
                let _ = hide(app, surface, against_top, rect.bottom - screen.top);
            }
        }
    }
}

/// The whole area of the screen `hwnd` is on.
fn monitor_area(hwnd: HWND) -> RECT {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) };
    info.rcMonitor
}

/// Hides a bar: up and out of the screen while fading when it sits against the top edge (`slide`,
/// `drop` pixels up), else fading while it shrinks a little where it is. Its windows are hidden
/// once it is out of sight (`HIDDEN_TIMER`).
fn hide(app: &App, surface: &Surface, slide: bool, drop: i32) -> windows::core::Result<()> {
    use windows::core::Interface;
    if surface.hidden.replace(true) {
        return Ok(());
    }
    HIDDEN_AT.with(|h| h.borrow_mut().insert(surface.hwnd.0 as isize, std::time::Instant::now()));
    let root: windows::UI::Composition::CompositionObject = surface.root.cast()?;
    let (w, h) = window_size(surface);
    if slide {
        crate::animate_v3(&app.compositor, &root, "Offset", Vector3 { X: 0.0, Y: -(drop as f32), Z: 0.0 }, HIDE_MS)?;
    } else {
        surface.root.SetCenterPoint(Vector3 { X: w / 2.0, Y: h / 2.0, Z: 0.0 })?;
        crate::animate_v3(&app.compositor, &root, "Scale", Vector3 { X: 0.94, Y: 0.94, Z: 1.0 }, HIDE_MS)?;
    }
    crate::animate_scalar(&app.compositor, &root, "Opacity", 0.0, HIDE_MS)?;
    crate::animate_scalar(&app.compositor, &surface.shadow.root.cast()?, "Opacity", 0.0, HIDE_MS)?;
    unsafe { windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(surface.hwnd), crate::HIDDEN_TIMER, HIDE_MS as u32 + 30, None) };
    Ok(())
}

/// Brings a hidden bar back where it was.
fn show(app: &App, surface: &Surface) -> windows::core::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, KillTimer, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos};
    use windows::core::Interface;
    if !surface.hidden.replace(false) {
        return Ok(());
    }
    unsafe {
        let _ = KillTimer(Some(surface.hwnd), crate::HIDDEN_TIMER);
        // The shadow first: it owns the bar, which then stays above it.
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        SetWindowPos(surface.shadow.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags)?;
        SetWindowPos(surface.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags)?;
    }
    surface.sync_shadow()?;
    let root: windows::UI::Composition::CompositionObject = surface.root.cast()?;
    crate::animate_v3(&app.compositor, &root, "Offset", Vector3 { X: 0.0, Y: 0.0, Z: 0.0 }, HIDE_MS)?;
    crate::animate_v3(&app.compositor, &root, "Scale", Vector3 { X: 1.0, Y: 1.0, Z: 1.0 }, HIDE_MS)?;
    crate::animate_scalar(&app.compositor, &root, "Opacity", 1.0, HIDE_MS)?;
    crate::animate_scalar(&app.compositor, &surface.shadow.root.cast()?, "Opacity", 1.0, HIDE_MS)
}

/// How much of a bar folded against the screen's top edge still shows (pixels at 100 %).
const PEEK: f32 = 4.0;

/// How a folded bar is folded.
#[derive(Clone, Copy)]
enum Fold {
    /// Up against the top edge, a few pixels still showing; it was at `top`.
    Up { top: i32 },
    /// Narrowed to its logo, `keep` pixels wide.
    Narrow { keep: f32 },
}

thread_local! {
    /// The folded bars, by window.
    static FOLDED: std::cell::RefCell<std::collections::HashMap<isize, Fold>> = Default::default();
}

/// The content visual of bar `hwnd`.
fn content_of(app: &App, hwnd: HWND) -> SpriteVisual {
    match find(app, hwnd) {
        Some(i) => app.extra_bars[i].content.clone(),
        None => app.bar_content.clone(),
    }
}

/// The bar's cells, for where its logo ends.
fn logo_end(app: &App, hwnd: HWND) -> Option<f32> {
    crate::cells_of(app, hwnd).iter().find(|c| c.item == bar::Item::Logo).map(|c| c.right)
}

/// Folds the floating bars the pointer has left, and unfolds one when the pointer comes to it:
/// against the top edge, up to a few pixels; elsewhere, narrowed to its logo. Call often.
pub fn autofold_tick(app: &App) {
    if !app.settings.bar_enabled {
        return;
    }
    let wanted = app.settings.bar_autofold;
    let mut at = windows::Win32::Foundation::POINT::default();
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut at) }.is_err() {
        return;
    }
    let busy = crate::panel::is_open() || crate::bar_busy();
    for surface in std::iter::once(&app.surfaces[crate::BAR]).chain(app.extra_bars.iter().map(|b| &b.surface)) {
        let key = surface.hwnd.0 as isize;
        let folded = FOLDED.with(|f| f.borrow().get(&key).copied());
        // A full-width bar stays unfolded.
        let on = wanted && !full_width_of(app, surface.hwnd);
        if !on {
            if folded.is_some() {
                let _ = unfold(app, surface);
            }
            continue;
        }
        let mut rect = RECT::default();
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(surface.hwnd, &mut rect) }.is_err() {
            continue;
        }
        let margin = (6.0 * app.scale).round() as i32;
        let right = match folded {
            Some(Fold::Narrow { keep }) => rect.left + keep.round() as i32,
            _ => rect.right,
        };
        let inside = at.x >= rect.left - margin && at.x < right + margin && at.y >= rect.top - margin && at.y < rect.bottom + margin;
        if folded.is_some() {
            if inside {
                let _ = unfold(app, surface);
            }
        } else if inside || busy {
            LEFT.with(|l| l.borrow_mut().remove(&key));
        } else {
            let since = LEFT.with(|l| *l.borrow_mut().entry(key).or_insert_with(std::time::Instant::now));
            if since.elapsed() >= linger(app) {
                LEFT.with(|l| l.borrow_mut().remove(&key));
                let screen = monitor_area(surface.hwnd);
                let against_top = (rect.top - screen.top) as f32 <= NEAR_TOP * app.scale;
                let _ = fold(app, surface, against_top, rect, screen);
            }
        }
    }
}

fn fold(app: &App, surface: &Surface, up: bool, rect: RECT, screen: RECT) -> windows::core::Result<()> {
    use windows::UI::Composition::CompositionObject;
    use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos};
    use windows::core::Interface;
    let content = content_of(app, surface.hwnd);
    let (w, h) = window_size(surface);
    crate::animate_scalar(&app.compositor, &surface.shadow.root.cast()?, "Opacity", 0.0, HIDE_MS)?;
    if up {
        // The window moves up at once, its content held where it was, then slides up after it.
        let top = screen.top + (PEEK * app.scale).round() as i32 - (rect.bottom - rect.top);
        let shift = (rect.top - top) as f32;
        surface.root.SetOffset(Vector3 { X: 0.0, Y: shift, Z: 0.0 })?;
        unsafe { SetWindowPos(surface.hwnd, None, rect.left, top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)? };
        let root: CompositionObject = surface.root.cast()?;
        crate::animate_v3(&app.compositor, &root, "Offset", Vector3 { X: 0.0, Y: 0.0, Z: 0.0 }, HIDE_MS)?;
        crate::animate_scalar(&app.compositor, &content.cast()?, "Opacity", 0.0, HIDE_MS)?;
        FOLDED.with(|f| f.borrow_mut().insert(surface.hwnd.0 as isize, Fold::Up { top: rect.top }));
    } else {
        let keep = logo_end(app, surface.hwnd).map_or(h, |end| end + (6.0 * app.scale).round()).max(h).min(w);
        surface.set_plate(0.0, 0.0, keep, h, Some((&app.compositor, HIDE_MS)))?;
        let clip = app.compositor.CreateInsetClip()?;
        content.SetClip(&clip)?;
        crate::animate_scalar(&app.compositor, &clip.cast()?, "RightInset", w - keep, HIDE_MS)?;
        // Once narrowed, the rest of the window lets clicks through.
        unsafe { windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(surface.hwnd), crate::FOLDED_TIMER, HIDE_MS as u32 + 30, None) };
        FOLDED.with(|f| f.borrow_mut().insert(surface.hwnd.0 as isize, Fold::Narrow { keep }));
    }
    Ok(())
}

/// A bar narrowed to its logo: the rest of its window lets clicks through.
pub fn on_folded(app: &App, hwnd: HWND) {
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), crate::FOLDED_TIMER);
    }
    if let Some(Fold::Narrow { keep }) = FOLDED.with(|f| f.borrow().get(&(hwnd.0 as isize)).copied()) {
        let surface = std::iter::once(&app.surfaces[crate::BAR]).chain(app.extra_bars.iter().map(|b| &b.surface)).find(|s| s.hwnd == hwnd);
        if let Some(surface) = surface {
            let (_, _, _, h) = surface.plate.get();
            unsafe {
                let region = CreateRectRgn(0, 0, keep.ceil() as i32, h.ceil() as i32);
                SetWindowRgn(hwnd, Some(region), true);
            }
        }
    }
}

fn unfold(app: &App, surface: &Surface) -> windows::core::Result<()> {
    use windows::UI::Composition::CompositionObject;
    use windows::Win32::Graphics::Gdi::SetWindowRgn;
    use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos};
    use windows::core::Interface;
    let Some(folded) = FOLDED.with(|f| f.borrow_mut().remove(&(surface.hwnd.0 as isize))) else { return Ok(()) };
    let content = content_of(app, surface.hwnd);
    let mut rect = RECT::default();
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(surface.hwnd, &mut rect)? };
    match folded {
        Fold::Up { top } => {
            // The window moves back at once, its content held where it was, then slides down.
            surface.root.SetOffset(Vector3 { X: 0.0, Y: (rect.top - top) as f32, Z: 0.0 })?;
            unsafe { SetWindowPos(surface.hwnd, None, rect.left, top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)? };
            let root: CompositionObject = surface.root.cast()?;
            crate::animate_v3(&app.compositor, &root, "Offset", Vector3 { X: 0.0, Y: 0.0, Z: 0.0 }, HIDE_MS)?;
            crate::animate_scalar(&app.compositor, &content.cast()?, "Opacity", 1.0, HIDE_MS)?;
        }
        Fold::Narrow { .. } => unsafe {
            let _ = KillTimer(Some(surface.hwnd), crate::FOLDED_TIMER);
            SetWindowRgn(surface.hwnd, None, true);
            let w = (rect.right - rect.left) as f32;
            let (_, _, _, h) = surface.plate.get();
            surface.set_plate(0.0, 0.0, w, h, Some((&app.compositor, HIDE_MS)))?;
            if let Ok(clip) = content.Clip().and_then(|c| c.cast::<windows::UI::Composition::InsetClip>()) {
                crate::animate_scalar(&app.compositor, &clip.cast()?, "RightInset", 0.0, HIDE_MS)?;
            }
        },
    }
    surface.sync_shadow()?;
    crate::animate_scalar(&app.compositor, &surface.shadow.root.cast()?, "Opacity", 1.0, HIDE_MS)
}

/// Unfolds bar `hwnd` at once, before it is placed again (a stretch, a screen changed).
pub fn unfold_now(app: &App, hwnd: HWND) {
    let surface = std::iter::once(&app.surfaces[crate::BAR]).chain(app.extra_bars.iter().map(|b| &b.surface)).find(|s| s.hwnd == hwnd);
    if let Some(surface) = surface {
        let _ = unfold(app, surface);
    }
}
