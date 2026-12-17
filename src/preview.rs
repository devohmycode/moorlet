//! Window previews above the dock, as the taskbar shows them: the pointer resting on the icon of
//! an open application shows a glass plate above it with a live thumbnail of each of its windows,
//! titled. A click on a thumbnail brings its window to the front; its cross, or a middle click,
//! closes it.
//!
//! The thumbnails are Windows' own (DWM): they are drawn by Windows into the plate's window and
//! follow their windows live, at no cost to Moorlet.

use std::time::{Duration, Instant};

use windows::UI::Color;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::{Vector2, Vector3};

use crate::{APP, App, DOCK, Surface};

pub const CLASS: PCWSTR = w!("MoorletPreview");

/// How long the pointer rests on an icon before its windows show, and how long it may be off both
/// the dock and the previews (on its way from one to the other) before they go.
const DELAY: Duration = Duration::from_millis(450);
const GRACE: Duration = Duration::from_millis(300);

/// Measures, in pixels at 100 %: the plate's padding, the space between two windows, a window's
/// title line, its thumbnail's height and narrowest and widest, and its cross.
const PAD: f32 = 8.0;
const GAP: f32 = 6.0;
const TITLE: f32 = 30.0;
const THUMB_H: f32 = 124.0;
const THUMB_MIN_W: f32 = 110.0;
const THUMB_MAX_W: f32 = 230.0;
const CROSS: f32 = 26.0;
/// At most this many windows are shown.
const MOST: usize = 8;

/// One window shown: its thumbnail, and its places in the plate's window (x, y, width, height).
struct Item {
    window: HWND,
    thumb: isize,
    cell: (f32, f32, f32, f32),
    cross: (f32, f32, f32, f32),
}

pub struct Preview {
    surface: Surface,
    highlight: ShapeVisual,
    highlight_shape: CompositionRoundedRectangleGeometry,
    labels: Vec<SpriteVisual>,
    items: Vec<Item>,
    /// The dock icon whose windows are shown.
    pub icon: Option<usize>,
    /// The icon the pointer rests on, and since when.
    pending: Option<(usize, Instant)>,
    /// When the pointer left both the dock's icon and the previews.
    left_at: Option<Instant>,
}

impl Preview {
    pub fn new(compositor: &Compositor, scale: f32) -> Result<Preview> {
        let radius = (10.0 * scale).round();
        let surface = crate::create_surface(compositor, CLASS, w!("Moorlet preview"), (0, 0, 200, 160), (0.0, 0.0, 200.0, 160.0), radius, scale, 0.6, false)?;
        // The window pointed at: a lighter rounded rectangle behind it.
        let highlight_shape = compositor.CreateRoundedRectangleGeometry()?;
        highlight_shape.SetCornerRadius(Vector2 { X: 7.0 * scale, Y: 7.0 * scale })?;
        let shape = compositor.CreateSpriteShapeWithGeometry(&highlight_shape)?;
        shape.SetFillBrush(&compositor.CreateColorBrushWithColor(Color { A: 0x24, R: 255, G: 255, B: 255 })?)?;
        let highlight = compositor.CreateShapeVisual()?;
        highlight.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        highlight.Shapes()?.Append(&shape)?;
        highlight.SetOpacity(0.0)?;
        surface.root.Children()?.InsertAtTop(&highlight)?;
        Ok(Preview { surface, highlight, highlight_shape, labels: Vec::new(), items: Vec::new(), icon: None, pending: None, left_at: None })
    }
}

/// Follows the pointer (every few tenths of a second): shows the windows of the open application
/// whose icon it rests on, switches to another's at once, and hides them once it is off both the
/// dock and the previews.
pub fn tick(app: &mut App) {
    let mut at = POINT::default();
    if unsafe { GetCursorPos(&mut at) }.is_err() {
        return;
    }
    let now = Instant::now();
    // A panel open (an icon's menu above all) would be covered: no previews meanwhile.
    if crate::panel::is_open() {
        app.preview.pending = None;
        if app.preview.icon.is_some() {
            hide(app);
        }
        return;
    }
    if app.preview.icon.is_some() {
        let mut rect = RECT::default();
        let _ = unsafe { GetWindowRect(app.preview.surface.hwnd, &mut rect) };
        if at.x >= rect.left && at.x < rect.right && at.y >= rect.top && at.y < rect.bottom {
            app.preview.left_at = None;
            return;
        }
    }
    let hovered = app.hovered.filter(|&i| app.icons.get(i).is_some_and(|icon| icon.running));
    match hovered {
        Some(i) => {
            app.preview.left_at = None;
            if app.preview.icon == Some(i) {
                return;
            }
            let since = match app.preview.pending {
                Some((j, t)) if j == i => t,
                _ => {
                    app.preview.pending = Some((i, now));
                    now
                }
            };
            // Another application's windows already shown: these follow at once.
            if app.preview.icon.is_some() || now.duration_since(since) >= DELAY {
                if let Err(e) = show(app, i) {
                    eprintln!("preview: {e}");
                }
            }
        }
        None => {
            app.preview.pending = None;
            if app.preview.icon.is_some() {
                let left = *app.preview.left_at.get_or_insert(now);
                if now.duration_since(left) >= GRACE {
                    hide(app);
                }
            }
        }
    }
}

/// Shows the windows of dock icon `i` above it.
fn show(app: &mut App, i: usize) -> Result<()> {
    hide(app);
    let windows = crate::running::windows_of(&app.icons[i].key);
    if windows.is_empty() {
        return Ok(());
    }
    let scale = app.scale;
    let px = |v: f32| (v * scale).round();
    let dest = app.preview.surface.hwnd;

    // Each window's thumbnail, as wide as its shape asks within bounds.
    let mut shown = Vec::new();
    for &window in windows.iter().take(MOST) {
        let Ok(thumb) = (unsafe { DwmRegisterThumbnail(dest, window) }) else { continue };
        let size = unsafe { DwmQueryThumbnailSourceSize(thumb) }.unwrap_or(SIZE { cx: 16, cy: 10 });
        let aspect = size.cx.max(1) as f32 / size.cy.max(1) as f32;
        shown.push((window, thumb, (px(THUMB_H) * aspect).clamp(px(THUMB_MIN_W), px(THUMB_MAX_W)), aspect));
    }
    if shown.is_empty() {
        return Ok(());
    }
    let (pad, gap, title, thumb_h) = (px(PAD), px(GAP), px(TITLE), px(THUMB_H));
    let width = 2.0 * pad + shown.iter().map(|s| s.2).sum::<f32>() + gap * (shown.len() - 1) as f32;
    let height = 2.0 * pad + title + thumb_h;

    let ink = if app.dark { crate::LIGHT_INK } else { crate::DARK_INK };
    let mut x = pad;
    let children = app.preview.surface.root.Children()?;
    for (window, thumb, w, aspect) in shown {
        let cell = (x, pad, w, title + thumb_h);
        let cross = (x + w - px(CROSS) - px(2.0), pad + (title - px(CROSS)) / 2.0, px(CROSS), px(CROSS));
        // The thumbnail keeps its window's shape, centred in its room.
        let (tw, th) = if w / thumb_h > aspect { (thumb_h * aspect, thumb_h) } else { (w, w / aspect) };
        let (tx, ty) = (x + (w - tw) / 2.0, pad + title + (thumb_h - th) / 2.0);
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT { left: tx as i32, top: ty as i32, right: (tx + tw) as i32, bottom: (ty + th) as i32 },
            fVisible: TRUE,
            fSourceClientAreaOnly: FALSE,
            ..Default::default()
        };
        let _ = unsafe { DwmUpdateThumbnailProperties(thumb, &properties) };

        // Its title, cut short to leave room for the cross, and the cross.
        let label = title_label(app, &window_title(window), w - px(CROSS) - px(12.0), px(12.0), ink)?;
        children.InsertAtTop(&sprite(app, &label, x + px(6.0), pad + (title - label.height) / 2.0)?)?;
        let mark = app.painter.label("\u{2715}", px(11.0), ink)?;
        children.InsertAtTop(&sprite(app, &mark, cross.0 + (cross.2 - mark.width) / 2.0, cross.1 + (cross.3 - mark.height) / 2.0)?)?;
        app.preview.items.push(Item { window, thumb, cell, cross });
        x += w + gap;
    }

    // Above the icon, inside the screen's work area.
    let dock = app.surfaces[DOCK].hwnd;
    let mut rect = RECT::default();
    unsafe { GetWindowRect(dock, &mut rect)? };
    let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(dock, MONITOR_DEFAULTTONEAREST), &mut monitor) };
    let work = monitor.rcWork;
    let icon = &app.icons[i];
    let (w, h) = (width as i32, height as i32);
    let left = (rect.left + icon.centre.round() as i32 - w / 2).clamp(work.left + 8, (work.right - 8 - w).max(work.left + 8));
    let top = rect.top + icon.top.round() as i32 - h - px(10.0) as i32;
    app.preview.surface.place_window(left, top, w, h, px(10.0), true)?;
    let root: CompositionObject = app.preview.surface.root.cast()?;
    app.preview.surface.root.SetOpacity(0.0)?;
    crate::animate_scalar(&app.compositor, &root, "Opacity", 1.0, 120)?;
    app.preview.icon = Some(i);
    crate::hide_tooltip(app);
    Ok(())
}

/// Hides the previews and lets their thumbnails go.
pub fn hide(app: &mut App) {
    let preview = &mut app.preview;
    for item in preview.items.drain(..) {
        let _ = unsafe { DwmUnregisterThumbnail(item.thumb) };
    }
    if let Ok(children) = preview.surface.root.Children() {
        for label in preview.labels.drain(..) {
            let _ = children.Remove(&label);
        }
    }
    let _ = preview.highlight.SetOpacity(0.0);
    if preview.icon.take().is_some() {
        unsafe {
            let _ = ShowWindow(preview.surface.hwnd, SW_HIDE);
            let _ = ShowWindow(preview.surface.shadow.hwnd, SW_HIDE);
        }
    }
}

/// Hides the previews, from outside (a click on the dock).
pub fn dismiss() {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            hide(app);
        }
    });
}

/// A sprite showing `label` at (`x`, `y`) in the plate's window, kept to be taken away on `hide`.
fn sprite(app: &mut App, label: &crate::icons::Label, x: f32, y: f32) -> Result<SpriteVisual> {
    let sprite = app.compositor.CreateSpriteVisual()?;
    sprite.SetBrush(&app.compositor.CreateSurfaceBrushWithSurface(&label.surface)?)?;
    sprite.SetSize(Vector2 { X: label.width, Y: label.height })?;
    sprite.SetOffset(Vector3 { X: x.round(), Y: y.round(), Z: 0.0 })?;
    app.preview.labels.push(sprite.clone());
    Ok(sprite)
}

/// `text` as a label no wider than `room`, cut short with an ellipsis when it must be.
fn title_label(app: &App, text: &str, room: f32, size: f32, ink: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F) -> Result<crate::icons::Label> {
    let mut label = app.painter.label(text, size, ink)?;
    let mut chars: Vec<char> = text.chars().collect();
    while label.width > room && chars.len() > 1 {
        let keep = ((chars.len() as f32 * room / label.width) as usize).clamp(1, chars.len() - 1);
        chars.truncate(keep);
        let cut: String = chars.iter().collect();
        label = app.painter.label(&format!("{}…", cut.trim_end()), size, ink)?;
    }
    Ok(label)
}

fn window_title(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    let n = unsafe { GetWindowTextW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..n.max(0) as usize])
}

/// The window under (`x`, `y`) in the plate's window, and whether the pointer is on its cross.
fn item_at(app: &App, x: f32, y: f32) -> Option<(usize, bool)> {
    let inside = |(l, t, w, h): (f32, f32, f32, f32)| x >= l && x < l + w && y >= t && y < t + h;
    let i = app.preview.items.iter().position(|item| inside(item.cell))?;
    Some((i, inside(app.preview.items[i].cross)))
}

/// The window under the pointer is highlighted.
fn hover(app: &mut App, x: f32, y: f32) {
    let preview = &app.preview;
    match item_at(app, x, y) {
        Some((i, _)) => {
            let (l, t, w, h) = preview.items[i].cell;
            let grow = 4.0 * app.scale;
            let _ = preview.highlight_shape.SetOffset(Vector2 { X: l - grow, Y: t - grow });
            let _ = preview.highlight_shape.SetSize(Vector2 { X: w + 2.0 * grow, Y: h + 2.0 * grow });
            let _ = preview.highlight.SetOpacity(1.0);
        }
        None => {
            let _ = preview.highlight.SetOpacity(0.0);
        }
    }
}

/// What a click on the previews does: brings a window to the front, or closes it.
enum Click {
    Front(HWND),
    Close(HWND),
}

pub extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let point = || ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
    match msg {
        // The previews never take the focus: the window clicked gets it.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let (x, y) = point();
            APP.with(|app| {
                if let Ok(mut app) = app.try_borrow_mut()
                    && let Some(app) = app.as_mut()
                {
                    hover(app, x, y);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_MBUTTONUP => {
            let (x, y) = point();
            let click = APP.with(|app| {
                let Ok(mut app) = app.try_borrow_mut() else { return None };
                let app = app.as_mut()?;
                let (i, on_cross) = item_at(app, x, y)?;
                let window = app.preview.items[i].window;
                hide(app);
                Some(if on_cross || msg == WM_MBUTTONUP { Click::Close(window) } else { Click::Front(window) })
            });
            match click {
                Some(Click::Front(window)) => crate::running::bring_to_front(window),
                Some(Click::Close(window)) => unsafe {
                    let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                },
                None => {}
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
