//! Glass panels: Moorlet's own menus, drawn like the bar instead of Windows' popup menus.
//!
//! A panel is a glass surface (see `create_surface`) whose content is drawn into one composition
//! surface: an optional header with a back button, section titles, lines with a Fluent icon, a
//! text, a detail or a switch, separators and notes. A line can open another page in the same
//! panel; the header's back button returns.
//!
//! `show` works like `TrackPopupMenu`: it runs its own message loop until the user picks a
//! command (returned) or dismisses the panel (0): Escape, a click elsewhere, or another window
//! coming to the front. Switches act at once and keep the panel open.

use std::time::Duration;

use windows::Foundation::TimeSpan;
use windows::UI::Color;
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_PROPERTIES1, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Direct2D::Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::{Vector2, Vector3};

use crate::{APP, DARK_INK, LIGHT_INK, PANEL_CLASS, Surface, create_surface};

/// One line of a page.
pub enum Row {
    /// A small dim title above a group of lines.
    Section(String),
    /// Picks a command and closes the panel. A Fluent icon, the text, and a dim detail on the right.
    Command { id: usize, glyph: Option<char>, text: String, detail: Option<String> },
    /// A switch, changed at once; the panel stays open and the page is built again.
    Toggle { id: usize, glyph: Option<char>, text: String, on: bool },
    /// An application: its icon (`picture`, a PNG, when given; else its file's), its name, and a
    /// switch when `switch` is given. Without a switch it picks `id` and closes, as a command;
    /// with one it acts at once.
    App { id: usize, path: String, picture: Option<Vec<u8>>, text: String, switch: Option<bool> },
    /// Opens page `page` in the same panel.
    Page { page: usize, glyph: Option<char>, text: String },
    /// Like a command, but the panel stays open and the page is built again.
    Action { id: usize, glyph: Option<char>, text: String },
    /// Large tiles side by side: an icon and a value in a colour, a name and a state.
    Tiles(Vec<Tile>),
    /// Measures side by side, sharing the line: a value in the accent colour above its name. The
    /// one being measured (`active`: its place and how far it is, 0 to 1) has a thin bar below.
    /// Its size does not depend on the values: the panel keeps its size while they come.
    Stats { items: Vec<Stat>, active: Option<(usize, f32)> },
    /// A gauge: a label and a value above a bar filled to `fraction` (0 to 1), and a dim detail below.
    Meter { label: String, value: String, fraction: f32, colour: Option<D2D1_COLOR_F>, detail: Option<String> },
    /// A large icon in a rounded square beside a title and dim lines (what is playing).
    Hero { glyph: char, title: String, lines: Vec<String> },
    /// Round buttons in the middle of the line, acting at once; the panel stays open.
    Buttons(Vec<Button>),
    /// Narrow columns side by side, each a text, a pictogram and a text (the next hours' weather).
    Columns(Vec<Column>),
    /// A text field, typed into at once (one per page). Enter returns `id`, as a command would;
    /// `typed` then gives the text.
    Input { id: usize, placeholder: String, value: String },
    /// A level to drag, click or move with the left and right arrows, from 0 to 1. Each change
    /// calls `toggle` with `id`; `slid` then gives the new level.
    /// `range` shows the level as a value between two bounds with its unit, such as "48 px";
    /// without it, as a percentage.
    /// `label`, when given, names it before its track (an application's volume), in place of a glyph.
    Slider { id: usize, glyph: Option<char>, value: f32, range: Option<(f32, f32, &'static str)>, label: Option<String> },
    /// A message (a notification): its title and the time on one line, its text below, dim; a
    /// click picks `id`, as a command does.
    Message { id: usize, title: String, body: String, time: String },
    /// Dim text that does nothing.
    Note(String),
    Separator,
}

pub struct Tile {
    pub glyph: char,
    pub value: String,
    pub name: String,
    pub state: String,
    pub colour: D2D1_COLOR_F,
}

/// A measure of a `Row::Stats`: "2364 Mb/s" above "Réception".
pub struct Stat {
    pub value: String,
    pub name: String,
}

pub struct Column {
    pub top: String,
    pub glyph: char,
    pub bottom: String,
}

pub struct Button {
    pub id: usize,
    pub glyph: char,
    /// Larger, and the one Enter presses; for a colour, the one chosen (it shows a check).
    pub primary: bool,
    /// A colour to choose: the button is a round swatch of it, without a glyph.
    pub colour: Option<D2D1_COLOR_F>,
}

pub const GREEN: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.42, g: 0.86, b: 0.60, a: 1.0 };
pub const AMBER: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.98, g: 0.75, b: 0.30, a: 1.0 };
pub const RED: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.98, g: 0.42, b: 0.42, a: 1.0 };

/// A battery's colour: green, amber under half, red under a fifth.
pub fn charge_colour(percent: f32) -> D2D1_COLOR_F {
    if percent < 20.0 {
        RED
    } else if percent < 50.0 {
        AMBER
    } else {
        GREEN
    }
}

/// What a page shows: a title (with a back button) for pages opened from another, and its lines.
pub struct Page {
    pub title: Option<String>,
    pub rows: Vec<Row>,
}

/// Sent to the panel when it stops being the active window: it closes.
const CLOSE: u32 = WM_APP + 7;

thread_local! {
    /// The lines of the page being built that can be dismissed, with the command dismissing
    /// picks (`dismissible`).
    static DISMISSIBLE: std::cell::RefCell<Vec<(usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Lets the line `row` of the page being built be dismissed (a notification cleared): pointed
/// at, it shows a cross on its right, and a right click on it offers « Effacer ». Either picks
/// `id`, as a command does. Call from `build`.
pub fn dismissible(row: usize, id: usize) {
    DISMISSIBLE.with(|s| s.borrow_mut().push((row, id)));
}

/// A choice offered by a right click on a line: the line, the command, its glyph and its text.
type Choice = (usize, usize, char, String);

thread_local! {
    /// More choices offered by a right click on a line of the page being built (`menu_choice`).
    static CHOICES: std::cell::RefCell<Vec<Choice>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Offers `text` in the menu a right click on line `row` of the page being built opens, above
/// « Effacer » when the line is dismissible: picking it calls `toggle` with `id`, and the panel
/// stays open with the page built again. Call from `build`.
pub fn menu_choice(row: usize, id: usize, glyph: char, text: &str) {
    CHOICES.with(|s| s.borrow_mut().push((row, id, glyph, text.to_string())));
}

/// The right-click choices of the page just built.
fn take_choices() -> Vec<Choice> {
    CHOICES.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

/// Builds page `n`, starting its dismissible lines afresh.
fn fresh(build: &mut dyn FnMut(usize) -> Page, n: usize) -> Page {
    CHOICES.with(|s| s.borrow_mut().clear());
    DISMISSIBLE.with(|s| s.borrow_mut().clear());
    STAYING.with(|s| s.borrow_mut().clear());
    LIVE.set(None);
    build(n)
}

/// The dismissible lines of the page just built.
fn take_dismissible() -> Vec<(usize, usize)> {
    DISMISSIBLE.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

thread_local! {
    /// The commands of the page being built that act and keep the panel open (`stays_open`).
    static STAYING: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The command waiting for a key combination (`listen`), and the last one pressed.
    static LISTEN: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static PRESSED: std::cell::Cell<Option<(u32, u32)>> = const { std::cell::Cell::new(None) };
}

/// Lets command `id` of the page being built act as a switch does: `toggle` is called with it
/// and the panel stays open, while the line keeps its detail on the right. For a text field,
/// Enter then calls `toggle` with its text in `typed`, and the field starts empty again.
/// Call from `build`.
pub fn stays_open(id: usize) {
    STAYING.with(|s| s.borrow_mut().push(id));
}

fn take_staying() -> Vec<usize> {
    STAYING.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

thread_local! {
    /// The command of the page being built whose field is live (`live`).
    static LIVE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Makes the text field `id` of the page being built live: the page is built again after every
/// change to the text (`typed` gives it), and the first line after the field is highlighted, so
/// Enter picks it. Without this call a page is not built again while typing. Call from `build`.
pub fn live(id: usize) {
    LIVE.set(Some(id));
}

fn take_live() -> Option<usize> {
    LIVE.take()
}

/// The panel now waits for a key combination for command `id`: the next key pressed with or
/// without Ctrl, Shift, Alt or the Windows key calls `toggle` with `id`, and `pressed` gives it.
/// Escape stops waiting; Backspace or Delete alone gives no key (clears it). Call from `toggle`.
pub fn listen(id: usize) {
    LISTEN.set(Some(id));
}

/// The command waiting for a key combination, if any.
pub fn listening() -> Option<usize> {
    LISTEN.get()
}

/// During the `toggle` call a combination makes: the combination pressed, as Windows' modifier
/// flags (`MOD_CONTROL`…) and the virtual key (0 when cleared). `None` in any other call.
pub fn pressed() -> Option<(u32, u32)> {
    PRESSED.get()
}

/// The modifier keys held now, as `RegisterHotKey` names them.
fn modifiers_held() -> u32 {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    let mut mods = 0;
    if down(VK_CONTROL) {
        mods |= MOD_CONTROL.0;
    }
    if down(VK_SHIFT) {
        mods |= MOD_SHIFT.0;
    }
    if down(VK_MENU) {
        mods |= MOD_ALT.0;
    }
    if down(VK_LWIN) || down(VK_RWIN) {
        mods |= MOD_WIN.0;
    }
    mods
}

/// The width of the cross at the right of a dismissible line, in logical pixels.
const CROSS: f32 = 36.0;

/// What is at `(x, y)` on the open panel: the cross of a dismissible line, or what `hit` finds.
fn aim(open: &Open, scale: f32, x: f32, y: f32) -> Option<Hit> {
    match hit(&open.page, &open.layout, scale, x, y) {
        Some(Hit::Row(i)) if open.dismiss.iter().any(|(row, _)| *row == i) && x >= open.layout.width - (OUTER + CROSS) * scale => Some(Hit::Dismiss(i)),
        other => other,
    }
}

/// The command that dismisses line `i`, if it can be.
fn dismissal(open: &Open, i: usize) -> Option<usize> {
    open.dismiss.iter().find(|(row, _)| *row == i).map(|(_, id)| *id)
}

thread_local! {
    /// The next panel is a menu: tighter lines, switches as check marks, and its pages open beside
    /// it rather than in its place (see `show_menu`).
    static MENU_NEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The panel being laid out or drawn is a menu.
    static COMPACT_NOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The panel being laid out or drawn can be pinned (a panel under the bar, not a menu), and
    /// whether it is: `None` when it cannot.
    static PIN_NOW: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// The pinned panels: their window, their shadow's window and what opens them (see `pin_key`).
    static PINNED: std::cell::RefCell<Vec<(HWND, HWND, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// What opens the next panel shown (a bar item's name), to find it again once pinned.
    static NEXT_KEY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Names what opens the next panel shown, such as its bar item: clicking it again while the
/// panel is pinned closes the panel (see `close_pinned`).
pub fn pin_key(key: &str) {
    NEXT_KEY.with(|k| *k.borrow_mut() = key.to_string());
}

/// Puts back the outer panel's pin when a panel opened over it closes.
struct PinNow(Option<bool>);

impl Drop for PinNow {
    fn drop(&mut self) {
        PIN_NOW.set(self.0);
    }
}

/// The band at the top of a pinnable panel without a title, where its pin sits.
const PIN_BAND: f32 = 30.0;

/// The pin's centre and radius, on the right of the header or of the pin's band.
fn pin_button(width: f32, titled: bool, scale: f32) -> (f32, f32, f32) {
    let cy = if titled { HEADER / 2.0 } else { PIN_BAND / 2.0 + 2.0 };
    (width - (OUTER + 20.0) * scale, cy * scale, 13.0 * scale)
}

/// Closes the pinned panel that `key` opens (its bar item clicked again); whether there was one.
pub fn close_pinned(key: &str) -> bool {
    let found = PINNED.with(|p| p.borrow().iter().find(|(_, _, k)| k == key).map(|(hwnd, _, _)| *hwnd));
    if let Some(hwnd) = found {
        unsafe {
            let _ = PostMessageW(Some(hwnd), CLOSE, WPARAM(FORCED), LPARAM(0));
        }
    }
    found.is_some()
}

/// A `CLOSE` that closes a pinned panel too (its bar item clicked again, another panel pinned).
const FORCED: usize = 2;

/// Pins the open panel, or lets it close as usual again. Pinned, it no longer counts as an open
/// menu: the dock hides as usual, clicks elsewhere reach their window, and only one panel stays
/// pinned (the one pinned before is closed, and hidden at once, since its loop resumes only when
/// this one's ends).
fn set_pinned(open: &Open, key: &str, pinned: bool) {
    let hwnd = open.surface.hwnd;
    if pinned {
        crate::MENU_OPEN.set(false);
        OPEN_PANEL.store(0, std::sync::atomic::Ordering::Relaxed);
        let others = PINNED.with(|p| std::mem::take(&mut *p.borrow_mut()));
        for (other, shadow, _) in others {
            unsafe {
                let _ = ShowWindow(other, SW_HIDE);
                let _ = ShowWindow(shadow, SW_HIDE);
                let _ = PostMessageW(Some(other), CLOSE, WPARAM(FORCED), LPARAM(0));
            }
        }
        PINNED.with(|p| p.borrow_mut().push((hwnd, open.surface.shadow.hwnd, key.to_string())));
    } else {
        PINNED.with(|p| p.borrow_mut().retain(|(h, _, _)| *h != hwnd));
        crate::MENU_OPEN.set(true);
        OPEN_PANEL.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// A command of a menu that opens page `n` beside it: this plus `n`.
const FLYOUT: usize = usize::MAX / 2;

/// Puts back the outer panel's density when a panel shown beside it closes.
struct Density(bool);

impl Drop for Density {
    fn drop(&mut self) {
        COMPACT_NOW.set(self.0);
    }
}

/// Shows a menu: as `show`, but compact, with its switches as check marks, and each of its pages
/// opening in a panel of its own beside it.
pub fn show_menu(owner: HWND, anchor: Anchor, build: &mut dyn FnMut(usize) -> Page, toggle: &mut dyn FnMut(usize)) -> usize {
    MENU_NEXT.set(true);
    show(owner, anchor, build, toggle)
}

/// Opens page `page` of a menu in a panel beside its line `row`; the command picked there, or 0.
fn flyout(owner: HWND, open: &Open, row: usize, page: usize, build: &mut dyn FnMut(usize) -> Page, toggle: &mut dyn FnMut(usize)) -> Result<usize> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(open.surface.hwnd, &mut rect)? };
    let top = rect.top + open.layout.rows.get(row).map_or(0.0, |r| r.0) as i32;
    let anchor = Anchor::Beside(POINT { x: rect.right - 2, y: top }, rect.left);
    // The page beside starts on `page`; the pages it opens in turn are its own, beside it too.
    over(owner, open, anchor, &mut |p| build(if p == 0 { page } else { p }), toggle)
}

/// The choices a right click on line `row` offers: those of `menu_choice`, then « Effacer » when
/// the line can be dismissed. Each is a command, its glyph and its text.
fn choices_of(open: &Open, row: usize) -> Vec<(usize, char, String)> {
    let mut choices: Vec<(usize, char, String)> =
        open.choices.iter().filter(|c| c.0 == row).map(|c| (c.1, c.2, c.3.clone())).collect();
    if let Some(id) = dismissal(open, row) {
        choices.push((id, '\u{E711}', "Effacer".to_string()));
    }
    choices
}

/// A menu at the pointer offering `choices` (a right click on a line). Returns the command
/// picked, or 0 when nothing was.
fn row_menu(owner: HWND, open: &Open, choices: &[(usize, char, String)]) -> Result<usize> {
    let mut at = POINT::default();
    unsafe { GetCursorPos(&mut at)? };
    let mut build = |_| Page {
        title: None,
        rows: choices.iter().map(|(id, glyph, text)| Row::Command { id: *id, glyph: Some(*glyph), text: text.clone(), detail: None }).collect(),
    };
    over(owner, open, Anchor::Below(at), &mut build, &mut |_| {})
}

/// Runs a menu over the open panel, then gives the panel back the pointer and the keyboard.
fn over(owner: HWND, open: &Open, anchor: Anchor, build: &mut dyn FnMut(usize) -> Page, toggle: &mut dyn FnMut(usize)) -> Result<usize> {
    MENU_NEXT.set(true);
    let picked = run(owner, anchor, build, toggle)?;
    // A pinned panel stays out of the open menus' rules (see `set_pinned`).
    if PIN_NOW.get() != Some(true) {
        OPEN_PANEL.store(open.surface.hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
        crate::MENU_OPEN.set(true);
    }
    unsafe {
        let _ = SetForegroundWindow(open.surface.hwnd);
    }
    Ok(picked)
}

/// The open panel's window, for the mouse hook (0 when none).
static OPEN_PANEL: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Watches every mouse button press on the screen while a panel is open: one outside the panel
/// closes it. Losing the focus is not enough, because a panel Windows did not let come to the
/// front never had the focus to lose.
unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let press = matches!(wparam.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN);
        let panel = OPEN_PANEL.load(std::sync::atomic::Ordering::Relaxed);
        if code >= 0 && press && panel != 0 {
            let hwnd = HWND(panel as *mut _);
            let at = (*(lparam.0 as *const MSLLHOOKSTRUCT)).pt;
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() && !(at.x >= rect.left && at.x < rect.right && at.y >= rect.top && at.y < rect.bottom) {
                let _ = PostMessageW(Some(hwnd), CLOSE, WPARAM(1), LPARAM(0));
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

thread_local! {
    /// When the last panel closed by a click outside it: that same click must not open it again
    /// (a click on the bar item whose panel is open closes it).
    static CLOSED_BY_CLICK: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// Whether a panel is open (from any thread).
pub fn is_open() -> bool {
    OPEN_PANEL.load(std::sync::atomic::Ordering::Relaxed) != 0
}

/// Whether a panel has just been closed by a click outside it (the click now reaching the bar).
pub fn just_closed_by_click() -> bool {
    CLOSED_BY_CLICK.get().is_some_and(|t| t.elapsed() < Duration::from_millis(400))
}

pub extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                let _ = PostMessageW(Some(hwnd), CLOSE, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            // Clicks must activate it, to get the keyboard.
            WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// What a place on the panel does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Back,
    /// The pin, top right: keeps the panel open, or lets it close again.
    Pin,
    /// The index of an actionable line in the page's rows.
    Row(usize),
    /// A button: its line and its index in that line.
    Button(usize, usize),
    /// The cross of a dismissible line: the line.
    Dismiss(usize),
}

/// A page laid out: its size and each line's place (top, bottom), in pixels.
struct Layout {
    width: f32,
    height: f32,
    header: f32,
    rows: Vec<(f32, f32)>,
}

/// Measures, in logical pixels.
const MIN_WIDTH: f32 = 260.0;
const OUTER: f32 = 6.0;
const HEADER: f32 = 48.0;
const SECTION: f32 = 30.0;
const LINE: f32 = 34.0;
const NOTE: f32 = 26.0;
const GAP: f32 = 9.0;
const TILES: f32 = 132.0;
const TILE_W: f32 = 124.0;
const STATS: f32 = 62.0;
const STAT_W: f32 = 100.0;
const METER: f32 = 44.0;
const METER_DETAIL: f32 = 18.0;
const HERO: f32 = 80.0;
const HERO_ART: f32 = 56.0;
const BUTTONS: f32 = 64.0;
const COLUMNS: f32 = 76.0;
const COLUMN_W: f32 = 52.0;
const INPUT: f32 = 50.0;
const SLIDER: f32 = 44.0;
const MESSAGE: f32 = 50.0;

thread_local! {
    /// Application icons already read, by path and size: the panel is drawn again every second.
    static ICONS: std::cell::RefCell<std::collections::HashMap<(String, i32), Option<(Vec<u8>, i32, i32)>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// An application's icon as premultiplied pixels, `size` pixels square: its `picture` (a PNG) when
/// given, else `path`'s own icon. Read once, then kept.
fn app_icon(path: &str, picture: Option<&[u8]>, name: &str, size: i32) -> Option<(Vec<u8>, i32, i32)> {
    // Several pictures can share one path (explorer.exe holds icons for others): the name tells them apart.
    let key = match picture {
        Some(_) => format!("{}|{name}", path.to_lowercase()),
        None => path.to_lowercase(),
    };
    ICONS.with(|icons| {
        icons
            .borrow_mut()
            .entry((key, size))
            .or_insert_with(|| {
                picture.and_then(|png| crate::icons::png_pixels(png, size).ok()).or_else(|| crate::icons::shell_icon_pixels(path, size).ok())
            })
            .clone()
    })
}
const INPUT_W: f32 = 300.0;

thread_local! {
    /// The text of the last panel's field when it closed.
    static TYPED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

thread_local! {
    /// The level a slider was last moved to.
    static SLID: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

/// The level a slider was moved to, for the `toggle` call it makes.
pub fn slid() -> f32 {
    SLID.get()
}

/// A slider's track, from left to right, in pixels from the panel's left edge.
fn slider_track(width: f32, scale: f32, labelled: bool) -> (f32, f32) {
    let left = if labelled { OUTER + 14.0 + LABEL_W + 10.0 } else { OUTER + 44.0 + 6.0 };
    (left * scale, width - (OUTER + 14.0 + 46.0) * scale)
}

/// The room a labelled slider keeps for its label.
const LABEL_W: f32 = 140.0;

/// The level at `x` on a slider's track.
fn slider_level(width: f32, scale: f32, x: f32, labelled: bool) -> f32 {
    let (left, right) = slider_track(width, scale, labelled);
    ((x - left) / (right - left)).clamp(0.0, 1.0)
}

/// What was typed in the field of the panel last shown.
pub fn typed() -> String {
    TYPED.with(|t| t.borrow().clone())
}

/// The page's text field: its command and its first text.
fn input_of(page: &Page) -> Option<(usize, String)> {
    page.rows.iter().find_map(|r| match r {
        Row::Input { id, value, .. } => Some((*id, value.clone())),
        _ => None,
    })
}

/// The clipboard's text, for Ctrl+V in a field.
pub fn clipboard_text() -> Option<String> {
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    unsafe {
        OpenClipboard(None).ok()?;
        let text = (|| {
            let handle = GetClipboardData(13).ok()?; // CF_UNICODETEXT
            let global = windows::Win32::Foundation::HGLOBAL(handle.0);
            let ptr = GlobalLock(global) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut n = 0;
            while *ptr.add(n) != 0 {
                n += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, n));
            let _ = GlobalUnlock(global);
            Some(text)
        })();
        let _ = CloseClipboard();
        // One line: a field holds no line breaks.
        text.map(|t| t.lines().next().unwrap_or("").to_string())
    }
}

struct Fonts {
    text: IDWriteTextFormat,
    small: IDWriteTextFormat,
    small_left: IDWriteTextFormat,
    section: IDWriteTextFormat,
    title: IDWriteTextFormat,
    /// A message's title: the text's size, semi-bold.
    title_small: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    /// The cross of a dismissible line.
    cross: IDWriteTextFormat,
    big_icon: IDWriteTextFormat,
    big_value: IDWriteTextFormat,
    /// A measure's value (`Row::Stats`).
    stat: IDWriteTextFormat,
    centred: IDWriteTextFormat,
    centred_small: IDWriteTextFormat,
    value: IDWriteTextFormat,
    big_symbol: IDWriteTextFormat,
    symbol: IDWriteTextFormat,
}

fn fonts(dwrite: &IDWriteFactory, scale: f32) -> Result<Fonts> {
    let make = |family: PCWSTR, weight: DWRITE_FONT_WEIGHT, size: f32, align: DWRITE_TEXT_ALIGNMENT| -> Result<IDWriteTextFormat> {
        unsafe {
            let f = dwrite.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size * scale, w!(""))?;
            f.SetTextAlignment(align)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(f)
        }
    };
    let ui = w!("Segoe UI Variable Text");
    Ok(Fonts {
        text: make(ui, DWRITE_FONT_WEIGHT_NORMAL, 13.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
        small: make(ui, DWRITE_FONT_WEIGHT_NORMAL, 12.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
        section: make(ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
        title: make(ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 15.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
        title_small: make(ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
        icon: make(w!("Segoe Fluent Icons"), DWRITE_FONT_WEIGHT_NORMAL, 15.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        cross: make(w!("Segoe Fluent Icons"), DWRITE_FONT_WEIGHT_NORMAL, 10.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        small_left: make(ui, DWRITE_FONT_WEIGHT_NORMAL, 12.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
        big_icon: make(w!("Segoe Fluent Icons"), DWRITE_FONT_WEIGHT_NORMAL, 38.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        big_value: make(ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 24.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        stat: make(ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 18.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        centred: make(ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        centred_small: make(ui, DWRITE_FONT_WEIGHT_NORMAL, 11.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        value: make(ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
        big_symbol: make(w!("Segoe UI Symbol"), DWRITE_FONT_WEIGHT_NORMAL, 32.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        symbol: make(w!("Segoe UI Symbol"), DWRITE_FONT_WEIGHT_NORMAL, 20.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
    })
}

fn text_width(dwrite: &IDWriteFactory, format: &IDWriteTextFormat, text: &str) -> f32 {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let Ok(layout) = dwrite.CreateTextLayout(&utf16, format, 4096.0, 100.0) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        let _ = layout.GetMetrics(&mut m);
        m.widthIncludingTrailingWhitespace
    }
}

fn lay_out(page: &Page, dwrite: &IDWriteFactory, f: &Fonts, scale: f32) -> Layout {
    let px = |v: f32| v * scale;
    // A menu's lines are tighter (see `show_menu`).
    let compact = COMPACT_NOW.get();
    let (line, note, section) = if compact { (28.0, 22.0, 24.0) } else { (LINE, NOTE, SECTION) };
    let mut width = px(MIN_WIDTH);
    let pinnable = PIN_NOW.get().is_some();
    if let Some(title) = &page.title {
        let pin = if pinnable { 40.0 } else { 0.0 };
        width = width.max(px(OUTER + 56.0 + 16.0 + pin) + text_width(dwrite, &f.title, title));
    }
    let header = match (&page.title, pinnable) {
        (Some(_), _) => px(HEADER),
        (None, true) => px(PIN_BAND),
        (None, false) => px(OUTER),
    };
    let mut y = header;
    let mut rows = Vec::with_capacity(page.rows.len());
    for row in &page.rows {
        // Icon column, text, then what sits on the right (a detail, a switch, a chevron).
        let (h, w) = match row {
            Row::Section(t) => (section, 2.0 * 14.0 + 2.0 * OUTER + text_width(dwrite, &f.section, t) / scale),
            Row::App { text, switch, .. } => {
                let s = if switch.is_some() { 24.0 + 40.0 } else { 0.0 };
                (line, 2.0 * OUTER + 44.0 + text_width(dwrite, &f.text, text) / scale + s + 14.0)
            }
            Row::Command { text, detail, .. } => {
                let d = detail.as_ref().map_or(0.0, |d| 24.0 + text_width(dwrite, &f.small, d) / scale);
                (line, 2.0 * OUTER + 44.0 + text_width(dwrite, &f.text, text) / scale + d + 14.0)
            }
            Row::Toggle { text, .. } => (line, 2.0 * OUTER + 44.0 + text_width(dwrite, &f.text, text) / scale + 24.0 + 40.0 + 14.0),
            Row::Page { text, .. } => (line, 2.0 * OUTER + 44.0 + text_width(dwrite, &f.text, text) / scale + 24.0 + 16.0 + 14.0),
            Row::Note(t) => (note, 2.0 * OUTER + 2.0 * 14.0 + text_width(dwrite, &f.small, t) / scale),
            Row::Separator => (GAP, 0.0),
            Row::Action { text, .. } => (line, 2.0 * OUTER + 44.0 + text_width(dwrite, &f.text, text) / scale + 14.0),
            Row::Tiles(tiles) => (TILES, 2.0 * OUTER + 8.0 + tiles.len() as f32 * TILE_W),
            Row::Stats { items, .. } => (STATS, 2.0 * OUTER + 8.0 + items.len() as f32 * STAT_W),
            Row::Meter { label, value, detail, .. } => {
                let line = text_width(dwrite, &f.text, label) + text_width(dwrite, &f.value, value);
                let d = detail.as_ref().map_or(0.0, |d| text_width(dwrite, &f.small_left, d));
                let h = if detail.is_some() { METER + METER_DETAIL } else { METER };
                (h, 2.0 * OUTER + 2.0 * 14.0 + 24.0 + line.max(d) / scale)
            }
            Row::Hero { title, lines, .. } => {
                let widest = lines.iter().map(|l| text_width(dwrite, &f.small_left, l)).fold(text_width(dwrite, &f.title, title), f32::max);
                (HERO, 2.0 * OUTER + 14.0 + HERO_ART + 14.0 + widest / scale + 14.0)
            }
            Row::Buttons(_) => (BUTTONS, 0.0),
            Row::Columns(columns) => (COLUMNS, 2.0 * OUTER + 16.0 + columns.len() as f32 * COLUMN_W),
            Row::Input { .. } => (INPUT, INPUT_W),
            Row::Message { .. } => (MESSAGE, 340.0),
            Row::Slider { label, .. } => (SLIDER, if label.is_some() { 2.0 * OUTER + 14.0 + LABEL_W + 10.0 + 120.0 + 60.0 } else { 0.0 }),
        };
        width = width.max(px(w));
        rows.push((y, y + px(h)));
        y += px(h);
    }
    // Long titles (a song's) are cut short rather than making the panel very wide.
    let width = width.min(px(MAX_WIDTH));
    Layout { width: width.ceil(), height: (y + px(OUTER)).ceil(), header, rows }
}

const MAX_WIDTH: f32 = 420.0;

fn actionable(row: &Row) -> bool {
    matches!(row, Row::Command { .. } | Row::Toggle { .. } | Row::Page { .. } | Row::Action { .. } | Row::Buttons(_) | Row::App { .. } | Row::Slider { .. } | Row::Message { .. })
}

/// Each button's centre (x) and radius, centred in a line `width` wide.
fn button_places(buttons: &[Button], width: f32, scale: f32) -> Vec<(f32, f32)> {
    let radius = |b: &Button| match (b.colour, b.primary) {
        (Some(_), _) => 14.0 * scale,
        (None, true) => 24.0 * scale,
        (None, false) => 18.0 * scale,
    };
    let gap = 18.0 * scale;
    let total: f32 = buttons.iter().map(|b| 2.0 * radius(b)).sum::<f32>() + gap * buttons.len().saturating_sub(1) as f32;
    let mut x = (width - total) / 2.0;
    buttons
        .iter()
        .map(|b| {
            let r = radius(b);
            let centre = x + r;
            x += 2.0 * r + gap;
            (centre, r)
        })
        .collect()
}

fn hit(page: &Page, layout: &Layout, scale: f32, x: f32, y: f32) -> Option<Hit> {
    if x < 0.0 || x > layout.width {
        return None;
    }
    if PIN_NOW.get().is_some() && y < layout.header {
        let (cx, cy, r) = pin_button(layout.width, page.title.is_some(), scale);
        if (x - cx).powi(2) + (y - cy).powi(2) <= (r + 4.0 * scale).powi(2) {
            return Some(Hit::Pin);
        }
    }
    if page.title.is_some() && y < layout.header {
        let (cx, cy, r) = back_button(scale);
        return ((x - cx).powi(2) + (y - cy).powi(2) <= (r + 4.0 * scale).powi(2)).then_some(Hit::Back);
    }
    let i = layout.rows.iter().position(|&(top, bottom)| y >= top && y < bottom).filter(|&i| actionable(&page.rows[i]))?;
    if let Row::Buttons(buttons) = &page.rows[i] {
        let cy = (layout.rows[i].0 + layout.rows[i].1) / 2.0;
        return button_places(buttons, layout.width, scale)
            .iter()
            .position(|&(cx, r)| (x - cx).powi(2) + (y - cy).powi(2) <= r * r)
            .map(|b| Hit::Button(i, b));
    }
    Some(Hit::Row(i))
}

/// The back button's centre and radius.
fn back_button(scale: f32) -> (f32, f32, f32) {
    ((OUTER + 22.0) * scale, HEADER / 2.0 * scale, 14.0 * scale)
}

/// The system's accent colour itself, for values that are neither good nor bad (tiles).
pub fn accent_colour() -> D2D1_COLOR_F {
    let c = UISettings::new().and_then(|s| s.GetColorValue(UIColorType::Accent)).unwrap_or(Color { A: 255, R: 0x4C, G: 0xC2, B: 0xFF });
    D2D1_COLOR_F { r: c.R as f32 / 255.0, g: c.G as f32 / 255.0, b: c.B as f32 / 255.0, a: 1.0 }
}

/// The system's accent colour for switches, lighter on the dark tint.
fn accent(dark: bool) -> D2D1_COLOR_F {
    // A colour the user chose instead (see `theme`).
    if let Some(c) = crate::theme::colour(dark) {
        return c;
    }
    let kind = if dark { UIColorType::AccentLight2 } else { UIColorType::AccentDark1 };
    let c = UISettings::new().and_then(|s| s.GetColorValue(kind)).unwrap_or(Color { A: 255, R: 0x4C, G: 0xC2, B: 0xFF });
    D2D1_COLOR_F { r: c.R as f32 / 255.0, g: c.G as f32 / 255.0, b: c.B as f32 / 255.0, a: 1.0 }
}

#[allow(clippy::too_many_arguments)]
fn paint(
    painter: &crate::icons::IconPainter,
    surface: &windows::UI::Composition::CompositionDrawingSurface,
    page: &Page,
    layout: &Layout,
    f: &Fonts,
    scale: f32,
    dark: bool,
    hover: Option<Hit>,
    typed: Option<&str>,
    dismiss: &[(usize, usize)],
) -> Result<()> {
    let ink = if dark { LIGHT_INK } else { DARK_INK };
    let dwrite = painter.dwrite();
    let compact = COMPACT_NOW.get();
    let px = |v: f32| v * scale;
    let accent = accent(dark);
    painter.draw(surface, |dc, o| unsafe {
        let brush = dc.CreateSolidColorBrush(&ink, None)?;
        let dim = dc.CreateSolidColorBrush(&D2D1_COLOR_F { a: 0.6, ..ink }, None)?;
        let faint = dc.CreateSolidColorBrush(&D2D1_COLOR_F { a: 0.12, ..ink }, None)?;
        let glow = dc.CreateSolidColorBrush(&D2D1_COLOR_F { a: 0.10, ..ink }, None)?;
        let text = |s: &str, format: &IDWriteTextFormat, x: f32, top: f32, w: f32, h: f32, b: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush| {
            let utf16 = crate::brands::glyphs(s);
            if let Ok(l) = dwrite.CreateTextLayout(&utf16, format, w.max(1.0), h) {
                crate::brands::apply(dwrite, &l, &utf16);
                crate::brands::paint(dc, &l, &s.encode_utf16().collect::<Vec<_>>(), dark);
                // Too long for its room: cut short with an ellipsis.
                if let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(format) {
                    let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                    let _ = l.SetTrimming(&trimming, &sign);
                }
                dc.DrawTextLayout(Vector2 { X: o.X + x, Y: o.Y + top }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        };
        let glyph = |g: char, x: f32, top: f32, h: f32, b: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush| {
            text(&g.to_string(), &f.icon, x, top, px(24.0), h, b)
        };
        let w = layout.width;

        if let Some(title) = &page.title {
            let (cx, cy, r) = back_button(scale);
            let fill = if hover == Some(Hit::Back) { &glow } else { &faint };
            dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: o.X + cx, Y: o.Y + cy }, radiusX: r, radiusY: r }, fill);
            glyph('\u{E76B}', cx - px(12.0), 0.0, px(HEADER), &brush);
            let pin_room = if PIN_NOW.get().is_some() { px(40.0) } else { 0.0 };
            text(title, &f.title, cx + r + px(12.0), 0.0, w - cx - r - px(24.0) - pin_room, px(HEADER), &brush);
        }
        // The pin: an outline while the panel closes as usual, filled in the accent once pinned.
        if let Some(pinned) = PIN_NOW.get() {
            let (cx, cy, r) = pin_button(w, page.title.is_some(), scale);
            if hover == Some(Hit::Pin) {
                dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: o.X + cx, Y: o.Y + cy }, radiusX: r, radiusY: r }, &glow);
            }
            let (g, b) = if pinned { ('\u{E841}', dc.CreateSolidColorBrush(&accent, None)?) } else { ('\u{E718}', dim.clone()) };
            glyph(g, cx - px(12.0), cy - px(12.0), px(24.0), &b);
        }

        for (i, row) in page.rows.iter().enumerate() {
            let (top, bottom) = layout.rows[i];
            let h = bottom - top;
            let inner = (px(OUTER), w - px(OUTER));
            let pointed = hover == Some(Hit::Row(i)) || hover == Some(Hit::Dismiss(i));
            if pointed {
                let r = D2D_RECT_F { left: o.X + inner.0, top: o.Y + top + px(1.0), right: o.X + inner.1, bottom: o.Y + bottom - px(1.0) };
                dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: px(7.0), radiusY: px(7.0) }, &glow);
            }
            let icon_x = inner.0 + px(8.0);
            let text_x = inner.0 + px(if compact { 36.0 } else { 44.0 });
            let right = inner.1 - px(14.0);
            // A dismissible line pointed at shows its cross on the right, ringed when pointed at.
            let cross = pointed && dismiss.iter().any(|(row, _)| *row == i);
            if cross {
                let line = if matches!(row, Row::Message { .. }) { px(32.0) } else { h };
                let (cx, cy) = (inner.1 - px(CROSS / 2.0), top + line / 2.0);
                if hover == Some(Hit::Dismiss(i)) {
                    dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: o.X + cx, Y: o.Y + cy }, radiusX: px(13.0), radiusY: px(13.0) }, &faint);
                }
                text("\u{E711}", &f.cross, cx - px(12.0), cy - px(12.0), px(24.0), px(24.0), &brush);
            }
            match row {
                Row::Section(t) => text(t, &f.section, inner.0 + px(14.0), top + px(4.0), right - inner.0, h - px(4.0), &dim),
                Row::Note(t) => {
                    // Notes are left-aligned: their format is the right-aligned small one, so lay it out to its width.
                    let tw = text_width(dwrite, &f.small, t);
                    text(t, &f.small, inner.0 + px(14.0), top, tw + 1.0, h, &dim)
                }
                Row::Separator => {
                    let y = o.Y + top + h / 2.0;
                    let a = Vector2 { X: o.X + inner.0 + px(8.0), Y: y };
                    let b = Vector2 { X: o.X + inner.1 - px(8.0), Y: y };
                    dc.DrawLine(a, b, &faint, px(1.0), None);
                }
                Row::App { path, picture, text: t, .. } => {
                    // The application's icon, 20 pixels at 100 %, centred in the icon column.
                    let size = px(20.0).round() as i32;
                    if let Some((pixels, iw, ih)) = app_icon(path, picture.as_deref(), t, size) {
                        let props = D2D1_BITMAP_PROPERTIES1 {
                            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                            dpiX: 96.0,
                            dpiY: 96.0,
                            ..Default::default()
                        };
                        if let Ok(bitmap) = dc.CreateBitmap(D2D_SIZE_U { width: iw as u32, height: ih as u32 }, Some(pixels.as_ptr() as *const _), (iw * 4) as u32, &props) {
                            let s = size as f32;
                            let x = o.X + icon_x + (px(24.0) - s) / 2.0;
                            let y = o.Y + top + (h - s) / 2.0;
                            let dest = D2D_RECT_F { left: x, top: y, right: x + s, bottom: y + s };
                            dc.DrawBitmap(&bitmap, Some(&dest), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
                        }
                    }
                    text(t, &f.text, text_x, top, right - text_x, h, &brush);
                }
                // In a menu a switch is a check mark before its name.
                Row::Toggle { text: t, on, .. } if compact => {
                    if *on {
                        glyph('\u{E73E}', icon_x, top, h, &brush);
                    }
                    text(t, &f.text, text_x, top, right - text_x, h, &brush);
                }
                Row::Command { glyph: g, text: t, .. } | Row::Toggle { glyph: g, text: t, .. } => {
                    if let Some(g) = g {
                        glyph(*g, icon_x, top, h, &brush);
                    }
                    text(t, &f.text, text_x, top, right - text_x, h, &brush);
                }
                Row::Page { glyph: g, text: t, .. } => {
                    if let Some(g) = g {
                        glyph(*g, icon_x, top, h, &brush);
                    }
                    text(t, &f.text, text_x, top, right - text_x, h, &brush);
                    glyph('\u{E76C}', right - px(18.0), top, h, &dim);
                }
                Row::Action { glyph: g, text: t, .. } => {
                    if let Some(g) = g {
                        glyph(*g, icon_x, top, h, &brush);
                    }
                    text(t, &f.text, text_x, top, right - text_x, h, &brush);
                }
                Row::Tiles(tiles) => {
                    // The tiles share the line's width, centred.
                    let tile_w = px(TILE_W);
                    let start = (w - tile_w * tiles.len() as f32) / 2.0;
                    for (k, tile) in tiles.iter().enumerate() {
                        let x = start + k as f32 * tile_w;
                        let colour = dc.CreateSolidColorBrush(&tile.colour, None)?;
                        text(&tile.glyph.to_string(), &f.big_icon, x, top + px(6.0), tile_w, px(50.0), &colour);
                        text(&tile.value, &f.big_value, x, top + px(56.0), tile_w, px(32.0), &colour);
                        text(&tile.name, &f.centred, x + px(4.0), top + px(88.0), tile_w - px(8.0), px(20.0), &brush);
                        text(&tile.state, &f.centred_small, x + px(4.0), top + px(106.0), tile_w - px(8.0), px(18.0), &dim);
                    }
                }
                Row::Stats { items, active } => {
                    // The measures share the line's width.
                    let left = inner.0 + px(4.0);
                    let cell = (right - left + px(10.0)) / items.len().max(1) as f32;
                    let colour = dc.CreateSolidColorBrush(&accent, None)?;
                    for (k, item) in items.iter().enumerate() {
                        let x = left + k as f32 * cell;
                        text(&item.value, &f.stat, x, top + px(6.0), cell, px(26.0), &colour);
                        text(&item.name, &f.centred_small, x, top + px(32.0), cell, px(18.0), &dim);
                        if let Some((at, fraction)) = active
                            && *at == k
                        {
                            let (bar_left, bar_right) = (o.X + x + px(18.0), o.X + x + cell - px(18.0));
                            let bar_top = o.Y + top + px(52.0);
                            let track = D2D_RECT_F { left: bar_left, top: bar_top, right: bar_right, bottom: bar_top + px(3.0) };
                            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: track, radiusX: px(1.5), radiusY: px(1.5) }, &faint);
                            let end = bar_left + (bar_right - bar_left) * fraction.clamp(0.0, 1.0);
                            if end > bar_left {
                                let bar = D2D_RECT_F { right: end.max(bar_left + px(3.0)), ..track };
                                dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: bar, radiusX: px(1.5), radiusY: px(1.5) }, &colour);
                            }
                        }
                    }
                }
                Row::Meter { label, value, fraction, colour, detail } => {
                    let left = inner.0 + px(14.0);
                    text(label, &f.text, left, top + px(4.0), right - left, px(22.0), &brush);
                    text(value, &f.value, left, top + px(4.0), right - left, px(22.0), &brush);
                    let bar_top = o.Y + top + px(30.0);
                    let track = D2D_RECT_F { left: o.X + left, top: bar_top, right: o.X + right, bottom: bar_top + px(6.0) };
                    dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: track, radiusX: px(3.0), radiusY: px(3.0) }, &faint);
                    let filled = fraction.clamp(0.0, 1.0);
                    if filled > 0.0 {
                        let fill = dc.CreateSolidColorBrush(&colour.unwrap_or(accent), None)?;
                        let end = (o.X + left + (right - left) * filled).max(o.X + left + px(6.0));
                        let bar = D2D_RECT_F { right: end, ..track };
                        dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: bar, radiusX: px(3.0), radiusY: px(3.0) }, &fill);
                    }
                    if let Some(d) = detail {
                        text(d, &f.small_left, left, top + px(40.0), right - left, px(18.0), &dim);
                    }
                }
                Row::Hero { glyph: g, title, lines } => {
                    let left = inner.0 + px(14.0);
                    let art = px(HERO_ART);
                    let art_top = top + (h - art) / 2.0;
                    let square = D2D_RECT_F { left: o.X + left, top: o.Y + art_top, right: o.X + left + art, bottom: o.Y + art_top + art };
                    let fill = dc.CreateSolidColorBrush(&D2D1_COLOR_F { a: 0.9, ..accent }, None)?;
                    dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: square, radiusX: px(10.0), radiusY: px(10.0) }, &fill);
                    let on_accent = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.8 }, None)?;
                    // A Fluent icon, or a Segoe UI Symbol pictogram (the weather's).
                    let font = if ('\u{E000}'..='\u{F8FF}').contains(g) { &f.big_icon } else { &f.big_symbol };
                    text(&g.to_string(), font, left, art_top, art, art, &on_accent);
                    let tx = left + art + px(14.0);
                    let block = px(22.0) + lines.len() as f32 * px(18.0);
                    let mut ty = top + (h - block) / 2.0;
                    text(title, &f.title, tx, ty, right - tx, px(22.0), &brush);
                    ty += px(22.0);
                    for line in lines {
                        text(line, &f.small_left, tx, ty, right - tx, px(18.0), &dim);
                        ty += px(18.0);
                    }
                }
                Row::Input { placeholder, .. } => {
                    let left = inner.0 + px(14.0);
                    let field = D2D_RECT_F { left: o.X + left, top: o.Y + top + px(8.0), right: o.X + right, bottom: o.Y + bottom - px(8.0) };
                    dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: field, radiusX: px(6.0), radiusY: px(6.0) }, &faint);
                    let line = dc.CreateSolidColorBrush(&accent, None)?;
                    dc.DrawLine(
                        Vector2 { X: field.left + px(4.0), Y: field.bottom - px(1.0) },
                        Vector2 { X: field.right - px(4.0), Y: field.bottom - px(1.0) },
                        &line,
                        px(2.0),
                        None,
                    );
                    let value = typed.unwrap_or("");
                    let tx = left + px(10.0);
                    let room = right - tx - px(10.0);
                    let fh = field.bottom - field.top;
                    if value.is_empty() {
                        text(placeholder, &f.small_left, tx, top + px(8.0), room, fh, &dim);
                    } else {
                        text(value, &f.small_left, tx, top + px(8.0), room, fh, &brush);
                    }
                    // The caret, after the text.
                    let cx = o.X + tx + text_width(dwrite, &f.small_left, value).min(room) + px(1.0);
                    dc.DrawLine(Vector2 { X: cx, Y: field.top + px(7.0) }, Vector2 { X: cx, Y: field.bottom - px(7.0) }, &brush, px(1.0), None);
                }
                Row::Message { title, body, time, .. } => {
                    let left = inner.0 + px(14.0);
                    let time_w = text_width(dwrite, &f.small, time) + px(4.0);
                    // The cross, when shown, takes the time's place.
                    text(title, &f.title_small, left, top + px(5.0), right - left - time_w.max(px(CROSS - 14.0)) - px(8.0), px(22.0), &brush);
                    if !cross {
                        text(time, &f.small, right - time_w, top + px(5.0), time_w, px(22.0), &dim);
                    }
                    text(body, &f.small_left, left, top + px(26.0), right - left, px(18.0), &dim);
                }
                Row::Slider { glyph: g, value, range, label, .. } => {
                    match label {
                        Some(l) => text(l, &f.text, inner.0 + px(14.0), top, px(LABEL_W), h, &brush),
                        None => {
                            if let Some(g) = g {
                                glyph(*g, icon_x, top, h, &brush);
                            }
                        }
                    }
                    let (left, end) = slider_track(w, scale, label.is_some());
                    let level = value.clamp(0.0, 1.0);
                    let cy = o.Y + top + h / 2.0;
                    let track = D2D_RECT_F { left: o.X + left, top: cy - px(2.0), right: o.X + end, bottom: cy + px(2.0) };
                    dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: track, radiusX: px(2.0), radiusY: px(2.0) }, &faint);
                    let knob_x = o.X + left + (end - left) * level;
                    let fill = dc.CreateSolidColorBrush(&accent, None)?;
                    if level > 0.0 {
                        let done = D2D_RECT_F { right: knob_x, ..track };
                        dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: done, radiusX: px(2.0), radiusY: px(2.0) }, &fill);
                    }
                    // The knob: a ring of the panel's ink around an accent dot, larger when pointed at.
                    let knob = Vector2 { X: knob_x, Y: cy };
                    let ring = dc.CreateSolidColorBrush(&D2D1_COLOR_F { a: 0.95, ..if dark { DARK_INK } else { LIGHT_INK } }, None)?;
                    dc.FillEllipse(&D2D1_ELLIPSE { point: knob, radiusX: px(10.0), radiusY: px(10.0) }, &ring);
                    dc.DrawEllipse(&D2D1_ELLIPSE { point: knob, radiusX: px(10.0), radiusY: px(10.0) }, &faint, px(1.0), None);
                    let dot = if hover == Some(Hit::Row(i)) { px(7.0) } else { px(5.0) };
                    dc.FillEllipse(&D2D1_ELLIPSE { point: knob, radiusX: dot, radiusY: dot }, &fill);
                    let shown = match range {
                        Some((low, high, unit)) => format!("{:.0}{unit}", low + level * (high - low)),
                        None => format!("{:.0}", level * 100.0),
                    };
                    text(&shown, &f.value, end, top, right - end, h, &brush);
                }
                Row::Columns(columns) => {
                    let cw = px(COLUMN_W);
                    let start = (w - cw * columns.len() as f32) / 2.0;
                    for (k, c) in columns.iter().enumerate() {
                        let x = start + k as f32 * cw;
                        text(&c.top, &f.centred_small, x, top + px(4.0), cw, px(18.0), &dim);
                        text(&c.glyph.to_string(), &f.symbol, x, top + px(22.0), cw, px(30.0), &brush);
                        text(&c.bottom, &f.centred, x, top + px(52.0), cw, px(20.0), &brush);
                    }
                }
                Row::Buttons(buttons) => {
                    let cy = o.Y + top + h / 2.0;
                    for (k, ((cx, r), b)) in button_places(buttons, w, scale).into_iter().zip(buttons).enumerate() {
                        let hovered = hover == Some(Hit::Button(i, k));
                        let point = Vector2 { X: o.X + cx, Y: cy };
                        if let Some(colour) = b.colour {
                            // A swatch: the colour, a ring when pointed at, a check when chosen.
                            let fill = dc.CreateSolidColorBrush(&colour, None)?;
                            dc.FillEllipse(&D2D1_ELLIPSE { point, radiusX: r, radiusY: r }, &fill);
                            if hovered || b.primary {
                                let ring = r + px(3.0);
                                dc.DrawEllipse(&D2D1_ELLIPSE { point, radiusX: ring, radiusY: ring }, &brush, px(if b.primary { 2.0 } else { 1.0 }), None);
                            }
                            if b.primary {
                                let light = colour.r * 0.3 + colour.g * 0.59 + colour.b * 0.11 > 0.6;
                                let mark = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: if light { 0.0 } else { 1.0 }, g: if light { 0.0 } else { 1.0 }, b: if light { 0.0 } else { 1.0 }, a: 0.9 }, None)?;
                                text(&'\u{E73E}'.to_string(), &f.icon, cx - r, top + h / 2.0 - r, 2.0 * r, 2.0 * r, &mark);
                            }
                        } else if b.primary {
                            let fill = dc.CreateSolidColorBrush(&D2D1_COLOR_F { a: if hovered { 1.0 } else { 0.9 }, ..accent }, None)?;
                            dc.FillEllipse(&D2D1_ELLIPSE { point, radiusX: r, radiusY: r }, &fill);
                            let on_accent = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.85 }, None)?;
                            text(&b.glyph.to_string(), &f.icon, cx - r, top + h / 2.0 - r, 2.0 * r, 2.0 * r, &on_accent);
                        } else {
                            dc.FillEllipse(&D2D1_ELLIPSE { point, radiusX: r, radiusY: r }, if hovered { &glow } else { &faint });
                            text(&b.glyph.to_string(), &f.icon, cx - r, top + h / 2.0 - r, 2.0 * r, 2.0 * r, &brush);
                        }
                    }
                }
            }
            if let Row::Command { detail: Some(d), .. } = row {
                text(d, &f.small, text_x, top, right - text_x, h, &dim);
            }
            let switch = match row {
                Row::Toggle { on, .. } if !compact => Some(*on),
                Row::App { switch, .. } => *switch,
                _ => None,
            };
            if let Some(on) = switch {
                // A pill switch: filled with the accent and its knob on the right when on.
                let (sw, sh) = (px(40.0), px(20.0));
                let left = o.X + right - sw;
                let cy = o.Y + top + h / 2.0;
                let rect = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left, top: cy - sh / 2.0, right: left + sw, bottom: cy + sh / 2.0 },
                    radiusX: sh / 2.0,
                    radiusY: sh / 2.0,
                };
                let knob_r = sh / 2.0 - px(4.0);
                if on {
                    let fill = dc.CreateSolidColorBrush(&accent, None)?;
                    dc.FillRoundedRectangle(&rect, &fill);
                    let knob = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.85 }, None)?;
                    let point = Vector2 { X: left + sw - sh / 2.0, Y: cy };
                    dc.FillEllipse(&D2D1_ELLIPSE { point, radiusX: knob_r, radiusY: knob_r }, &knob);
                } else {
                    dc.DrawRoundedRectangle(&rect, &dim, px(1.0), None);
                    let point = Vector2 { X: left + sh / 2.0, Y: cy };
                    dc.FillEllipse(&D2D1_ELLIPSE { point, radiusX: knob_r, radiusY: knob_r }, &dim);
                }
            }
        }
        dc.SetTransform(&windows_numerics::Matrix3x2::identity());
        Ok(())
    })
}

/// Where a panel opens: its top-left corner below a point (the bar's items), or centred above a
/// point (the dock's icons). Either way it stays inside the screen.
#[derive(Clone, Copy)]
pub enum Anchor {
    Below(POINT),
    Above(POINT),
    /// Beside a menu: its top-left corner at the point, or, without room on the right, its right
    /// edge at the menu's left edge (the number).
    Beside(POINT, i32),
    /// Centred horizontally on the point's `x`, its top edge at the point's `y`.
    Centred(POINT),
}

fn place(anchor: Anchor, w: i32, h: i32) -> (i32, i32) {
    match anchor {
        Anchor::Below(at) => fit(at, w, h),
        Anchor::Above(at) => fit(POINT { x: at.x - w / 2, y: at.y - h }, w, h),
        Anchor::Centred(at) => fit(POINT { x: at.x - w / 2, y: at.y }, w, h),
        Anchor::Beside(at, left) => {
            let (x, y) = fit(at, w, h);
            if x < at.x { fit(POINT { x: left - w + 2, y: at.y }, w, h) } else { (x, y) }
        }
    }
}

/// The panel's window and content, and the page shown.
struct Open {
    anchor: Anchor,
    surface: Surface,
    content: windows::UI::Composition::SpriteVisual,
    drawing: windows::UI::Composition::CompositionDrawingSurface,
    page: Page,
    layout: Layout,
    hover: Option<Hit>,
    /// The page's text field, as typed so far: its command and its text.
    typed: Option<(usize, String)>,
    /// The page's dismissible lines and the command dismissing each picks.
    dismiss: Vec<(usize, usize)>,
    /// The page's extra right-click choices (`menu_choice`).
    choices: Vec<Choice>,
    /// The page's commands that act and stay open (`stays_open`).
    stay: Vec<usize>,
    /// The command of the page's live text field (`live`).
    live: Option<usize>,
}

/// Shows a panel whose top-left corner is at `at` (moved to fit the screen), starting on page 0.
/// `build` makes a page from its number; `toggle` acts on a switch. Returns the command picked, or 0.
pub fn show(owner: HWND, anchor: Anchor, build: &mut dyn FnMut(usize) -> Page, toggle: &mut dyn FnMut(usize)) -> usize {
    match run(owner, anchor, build, toggle) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("panel: {e}");
            0
        }
    }
}

fn run(owner: HWND, anchor: Anchor, build: &mut dyn FnMut(usize) -> Page, toggle: &mut dyn FnMut(usize)) -> Result<usize> {
    let compact = MENU_NEXT.replace(false);
    let _density = Density(COMPACT_NOW.replace(compact));
    // A panel under the bar can be pinned; a menu, or a panel over the dock, cannot.
    let pinnable = !compact && matches!(anchor, Anchor::Below(_));
    let _pin = PinNow(PIN_NOW.replace(pinnable.then_some(false)));
    let key = NEXT_KEY.with(|k| std::mem::take(&mut *k.borrow_mut()));
    // A panel beside a menu: its first page's Back closes it.
    let beside = matches!(anchor, Anchor::Beside(..));
    let Some((compositor, scale, dark, tint)) = APP.with(|app| {
        let app = app.try_borrow().ok()?;
        let app = app.as_ref()?;
        // Panels are a little more solid than the bar: their text must read over anything.
        Some((app.compositor.clone(), app.scale, app.dark, crate::glass(app, false).0.max(0.62)))
    }) else {
        return Ok(0);
    };
    let fonts = APP.with(|app| -> Result<Fonts> {
        let app = app.borrow();
        fonts(app.as_ref().map(|a| a.painter.dwrite()).ok_or_else(|| Error::from(E_FAIL))?, scale)
    })?;

    let mut stack = vec![0usize];
    let page = fresh(build, 0);
    let dismiss = take_dismissible();
    let choices = take_choices();
    let stay = take_staying();
    let live = take_live();
    let layout = APP.with(|app| lay_out(&page, app.borrow().as_ref().unwrap().painter.dwrite(), &fonts, scale));
    let (w, h) = (layout.width as i32, layout.height as i32);
    let (x, y) = place(anchor, w, h);
    let radius = 14.0 * scale;
    let surface = create_surface(&compositor, PANEL_CLASS, w!("Moorlet"), (x, y, w, h), (0.0, 0.0, w as f32, h as f32), radius, scale, 0.9, false)?;
    surface.tint_brush.SetColor(if dark { crate::DARK_TINT } else { crate::LIGHT_TINT })?;
    surface.tint.SetOpacity(tint)?;
    let content = compositor.CreateSpriteVisual()?;
    surface.root.Children()?.InsertAtTop(&content)?;
    let drawing = APP.with(|app| app.borrow().as_ref().unwrap().painter.surface(w as f32, h as f32))?;
    content.SetSize(Vector2 { X: w as f32, Y: h as f32 })?;
    content.SetBrush(&compositor.CreateSurfaceBrushWithSurface(&drawing)?)?;
    let typed = input_of(&page);
    let mut open = Open { anchor, surface, content, drawing, page, layout, hover: None, typed, dismiss, choices, stay, live };
    TYPED.with(|t| t.borrow_mut().clear());
    redraw(&open, &fonts, scale, dark)?;

    // In: a short fade while it settles from a little higher.
    open.surface.root.SetOpacity(0.0)?;
    // It comes from the side it opens from: down from the bar, up from the dock.
    let from = if matches!(anchor, Anchor::Above(_)) { 6.0 } else { -6.0 };
    open.surface.root.SetOffset(Vector3 { X: 0.0, Y: from * scale, Z: 0.0 })?;
    open.surface.place_window(x, y, w, h, radius, true)?;
    unsafe {
        let _ = SetForegroundWindow(open.surface.hwnd);
        let _ = SetFocus(Some(open.surface.hwnd));
    }
    let fade = compositor.CreateScalarKeyFrameAnimation()?;
    fade.InsertKeyFrame(1.0, 1.0)?;
    fade.SetDuration(TimeSpan::from(Duration::from_millis(140)))?;
    open.surface.root.StartAnimation(&HSTRING::from("Opacity"), &fade)?;
    let slide = compositor.CreateVector3KeyFrameAnimation()?;
    slide.InsertKeyFrame(1.0, Vector3 { X: 0.0, Y: 0.0, Z: 0.0 })?;
    slide.SetDuration(TimeSpan::from(Duration::from_millis(160)))?;
    open.surface.root.StartAnimation(&HSTRING::from("Offset"), &slide)?;

    // What it shows is read again every second (levels, what is playing).
    unsafe { SetTimer(Some(open.surface.hwnd), REFRESH_TIMER, 1000, None) };
    OPEN_PANEL.store(open.surface.hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
    let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0) }.ok();
    crate::MENU_OPEN.set(true);
    let mut picked = 0usize;
    let mut tracking = false;
    // The slider being dragged: its line.
    let mut dragging: Option<usize> = None;
    let mut msg = MSG::default();
    'events: loop {
        unsafe {
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                // WM_QUIT: hand it back to the main loop.
                PostQuitMessage(msg.wParam.0 as i32);
                break;
            }
        }
        let mine = msg.hwnd == open.surface.hwnd;
        let point = || {
            let x = (msg.lParam.0 & 0xFFFF) as i16 as f32;
            let y = ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as f32;
            (x, y)
        };
        // What a choice does: a command closes, a switch acts and stays, a page opens, Back returns.
        let mut act = |open: &mut Open, target: Hit, stack: &mut Vec<usize>| -> Option<usize> {
            match target {
                // Handled by the loop, which owns what pinning changes.
                Hit::Pin => {}
                Hit::Back => {
                    if stack.len() > 1 {
                        stack.pop();
                    } else if beside {
                        return Some(0);
                    }
                }
                Hit::Row(i) => match &open.page.rows[i] {
                    Row::Command { id, .. } if open.stay.contains(id) => toggle(*id),
                    Row::Command { id, .. } | Row::App { id, switch: None, .. } | Row::Message { id, .. } => return Some(*id),
                    Row::App { id, .. } => toggle(*id),
                    Row::Toggle { id, .. } | Row::Action { id, .. } => toggle(*id),
                    Row::Page { page, .. } if compact => return Some(FLYOUT + *page),
                    Row::Page { page, .. } => stack.push(*page),
                    _ => return None,
                },
                Hit::Button(i, k) => {
                    if let Row::Buttons(buttons) = &open.page.rows[i]
                        && let Some(b) = buttons.get(k)
                    {
                        toggle(b.id);
                    }
                }
                // Dismissing acts and stays: the line goes when the page is built again.
                Hit::Dismiss(i) => {
                    if let Some(id) = dismissal(open, i) {
                        toggle(id);
                    }
                }
            }
            None
        };
        // Moves a slider to `level`, tells `toggle`, and shows it there at once.
        let slide = |open: &mut Open, i: usize, level: f32, toggle: &mut dyn FnMut(usize)| {
            if let Row::Slider { id, value, .. } = &mut open.page.rows[i] {
                *value = level;
                SLID.set(level);
                toggle(*id);
            }
        };
        match msg.message {
            // Pinned, it stays through clicks elsewhere and other windows coming to the front.
            CLOSE if mine && PIN_NOW.get() == Some(true) && msg.wParam.0 != FORCED => continue,
            CLOSE if mine => {
                if msg.wParam.0 == 1 {
                    CLOSED_BY_CLICK.set(Some(std::time::Instant::now()));
                }
                break;
            }
            // Not while a slider is dragged: the level read back could lag behind the pointer.
            WM_TIMER if mine && msg.wParam.0 == REFRESH_TIMER && dragging.is_some() => continue,
            WM_TIMER if mine && msg.wParam.0 == REFRESH_TIMER => {
                let hover = open.hover;
                show_page(&mut open, fresh(build, *stack.last().unwrap()), &fonts, scale, dark, &compositor)?;
                open.hover = hover.filter(|&h| still_there(&open.page, h));
                redraw(&open, &fonts, scale, dark)?;
                continue;
            }
            WM_MOUSEMOVE if mine && dragging.is_some() => {
                let (x, _) = point();
                let labelled = matches!(&open.page.rows[dragging.unwrap()], Row::Slider { label: Some(_), .. });
                let level = slider_level(open.layout.width, scale, x, labelled);
                slide(&mut open, dragging.unwrap(), level, toggle);
                redraw(&open, &fonts, scale, dark)?;
                continue;
            }
            WM_MOUSEMOVE if mine => {
                if !tracking {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: open.surface.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    tracking = true;
                }
                let (x, y) = point();
                let over = aim(&open, scale, x, y);
                if over != open.hover {
                    open.hover = over;
                    redraw(&open, &fonts, scale, dark)?;
                }
                continue;
            }
            crate::WM_MOUSELEAVE if mine => {
                tracking = false;
                if open.hover.take().is_some() {
                    redraw(&open, &fonts, scale, dark)?;
                }
                continue;
            }
            WM_LBUTTONDOWN if mine => {
                // A slider follows the pointer from the press until the release.
                let (x, y) = point();
                if let Some(Hit::Row(i)) = hit(&open.page, &open.layout, scale, x, y)
                    && matches!(open.page.rows[i], Row::Slider { .. })
                {
                    dragging = Some(i);
                    open.hover = Some(Hit::Row(i));
                    unsafe { SetCapture(open.surface.hwnd) };
                    let labelled = matches!(&open.page.rows[i], Row::Slider { label: Some(_), .. });
                    let level = slider_level(open.layout.width, scale, x, labelled);
                    slide(&mut open, i, level, toggle);
                    redraw(&open, &fonts, scale, dark)?;
                }
                continue;
            }
            WM_RBUTTONDOWN if mine => continue,
            // A right click on a line with choices (to dismiss it, or those the page offers) opens a menu of them.
            WM_RBUTTONUP if mine => {
                let (x, y) = point();
                if let Some(Hit::Row(i) | Hit::Dismiss(i)) = aim(&open, scale, x, y)
                    && let choices = choices_of(&open, i)
                    && !choices.is_empty()
                {
                    open.hover = Some(Hit::Row(i));
                    redraw(&open, &fonts, scale, dark)?;
                    match row_menu(owner, &open, &choices)? {
                        0 if closed_outside(&open) => break 'events,
                        0 => {}
                        id => {
                            // The menu emptied the typed text: a live page is built again with its field's.
                            if let Some((_, text)) = &open.typed {
                                TYPED.with(|t| *t.borrow_mut() = text.clone());
                            }
                            // As the cross: acts, and the panel stays without the line.
                            toggle(id);
                            show_page(&mut open, fresh(build, *stack.last().unwrap()), &fonts, scale, dark, &compositor)?;
                        }
                    }
                    redraw(&open, &fonts, scale, dark)?;
                }
                continue;
            }
            WM_LBUTTONUP if mine && dragging.is_some() => {
                dragging = None;
                unsafe {
                    let _ = ReleaseCapture();
                }
                continue;
            }
            WM_LBUTTONUP if mine && matches!(aim(&open, scale, point().0, point().1), Some(Hit::Pin)) => {
                let pinned = PIN_NOW.get() != Some(true);
                PIN_NOW.set(Some(pinned));
                set_pinned(&open, &key, pinned);
                redraw(&open, &fonts, scale, dark)?;
                continue;
            }
            WM_LBUTTONUP if mine => {
                let (x, y) = point();
                // A click stops waiting for a key combination (another line can start again).
                LISTEN.set(None);
                if let Some(target) = aim(&open, scale, x, y) {
                    let before = stack.clone();
                    if let Some(id) = act(&mut open, target, &mut stack) {
                        if id >= FLYOUT {
                            let Hit::Row(row) = target else { continue };
                            match flyout(owner, &open, row, id - FLYOUT, build, toggle)? {
                                0 if closed_outside(&open) => break 'events,
                                0 => {
                                    redraw(&open, &fonts, scale, dark)?;
                                    continue;
                                }
                                id => {
                                    picked = id;
                                    break 'events;
                                }
                            }
                        }
                        picked = id;
                        break 'events;
                    }
                    let hover = open.hover;
                    show_page(&mut open, fresh(build, *stack.last().unwrap()), &fonts, scale, dark, &compositor)?;
                    // On the same page, the pointer is still over what it was over.
                    open.hover = hover.filter(|&h| stack == before && still_there(&open.page, h));
                    redraw(&open, &fonts, scale, dark)?;
                }
                continue;
            }
            // Waiting for a key combination: modifiers alone wait on, Escape stops, any other key
            // with the modifiers held is the combination.
            WM_KEYDOWN | WM_SYSKEYDOWN if mine && LISTEN.get().is_some() => {
                let key = VIRTUAL_KEY(msg.wParam.0 as u16);
                let modifier = matches!(
                    key,
                    VK_SHIFT | VK_CONTROL | VK_MENU | VK_LSHIFT | VK_RSHIFT | VK_LCONTROL | VK_RCONTROL | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN
                );
                if modifier {
                    continue;
                }
                let id = LISTEN.take().unwrap();
                let mods = modifiers_held();
                if key != VK_ESCAPE {
                    PRESSED.set(Some(if mods == 0 && matches!(key, VK_BACK | VK_DELETE) { (0, 0) } else { (mods, key.0 as u32) }));
                    toggle(id);
                    PRESSED.set(None);
                }
                let hover = open.hover;
                show_page(&mut open, fresh(build, *stack.last().unwrap()), &fonts, scale, dark, &compositor)?;
                open.hover = hover.filter(|&h| still_there(&open.page, h));
                redraw(&open, &fonts, scale, dark)?;
                continue;
            }
            WM_CHAR if mine => {
                // Text typed into the page's field.
                if let Some((_, text)) = open.typed.as_mut()
                    && let Some(c) = char::from_u32(msg.wParam.0 as u32)
                    && !c.is_control()
                {
                    text.push(c);
                    if open.live.is_some() {
                        rebuild_live(&mut open, build, *stack.last().unwrap(), &fonts, scale, dark, &compositor)?;
                    } else {
                        redraw(&open, &fonts, scale, dark)?;
                    }
                }
                continue;
            }
            // With a field: keys edit it, except moving through the lines, Escape, and Enter on a
            // highlighted line, which act as usual.
            WM_KEYDOWN | WM_SYSKEYDOWN
                if mine
                    && open.typed.is_some()
                    && !matches!(VIRTUAL_KEY(msg.wParam.0 as u16), VK_UP | VK_DOWN | VK_ESCAPE)
                    && !(VIRTUAL_KEY(msg.wParam.0 as u16) == VK_RETURN && open.hover.is_some()) =>
            {
                let key = VIRTUAL_KEY(msg.wParam.0 as u16);
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                // A field marked `stays_open`: Enter hands its text to `toggle`, empties it, and the
                // panel stays with the page built again.
                if key == VK_RETURN
                    && let Some((id, _)) = open.typed
                    && open.stay.contains(&id)
                {
                    let (_, text) = open.typed.take().unwrap();
                    TYPED.with(|t| *t.borrow_mut() = text);
                    toggle(id);
                    TYPED.with(|t| t.borrow_mut().clear());
                    show_page(&mut open, fresh(build, *stack.last().unwrap()), &fonts, scale, dark, &compositor)?;
                    redraw(&open, &fonts, scale, dark)?;
                    continue;
                }
                let (id, text) = open.typed.as_mut().unwrap();
                match key {
                    VK_RETURN => {
                        picked = *id;
                        break 'events;
                    }
                    VK_BACK => {
                        text.pop();
                        if open.live.is_some() {
                            rebuild_live(&mut open, build, *stack.last().unwrap(), &fonts, scale, dark, &compositor)?;
                        } else {
                            redraw(&open, &fonts, scale, dark)?;
                        }
                    }
                    VK_V if ctrl => {
                        if let Some(pasted) = clipboard_text() {
                            text.push_str(&pasted);
                            if open.live.is_some() {
                                rebuild_live(&mut open, build, *stack.last().unwrap(), &fonts, scale, dark, &compositor)?;
                            } else {
                                redraw(&open, &fonts, scale, dark)?;
                            }
                        }
                    }
                    // Other keys become characters (WM_CHAR).
                    _ => unsafe {
                        let _ = TranslateMessage(&msg);
                    },
                }
                continue;
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if mine => {
                let key = VIRTUAL_KEY(msg.wParam.0 as u16);
                let targets: Vec<usize> = (0..open.page.rows.len()).filter(|&i| actionable(&open.page.rows[i])).collect();
                let current = match open.hover {
                    Some(Hit::Row(i) | Hit::Button(i, _) | Hit::Dismiss(i)) => targets.iter().position(|&t| t == i),
                    _ => None,
                };
                match key {
                    VK_ESCAPE => break 'events,
                    VK_DOWN | VK_UP if !targets.is_empty() => {
                        let n = targets.len();
                        let next = match (current, key) {
                            (None, VK_DOWN) => 0,
                            (None, _) => n - 1,
                            (Some(c), VK_DOWN) => (c + 1) % n,
                            (Some(c), _) => (c + n - 1) % n,
                        };
                        open.hover = Some(keyboard_hit(&open.page, targets[next]));
                        redraw(&open, &fonts, scale, dark)?;
                    }
                    // On a slider, the arrows move it by twentieths.
                    VK_LEFT | VK_RIGHT
                        if let Some(Hit::Row(i)) = open.hover
                            && let Row::Slider { value, .. } = open.page.rows[i] =>
                    {
                        let step = if key == VK_LEFT { -0.05 } else { 0.05 };
                        let level = (((value + step) * 20.0).round() / 20.0).clamp(0.0, 1.0);
                        slide(&mut open, i, level, toggle);
                        redraw(&open, &fonts, scale, dark)?;
                    }
                    VK_LEFT | VK_BACK if stack.len() == 1 && beside => break 'events,
                    VK_LEFT | VK_BACK if stack.len() > 1 => {
                        stack.pop();
                        show_page(&mut open, fresh(build, *stack.last().unwrap()), &fonts, scale, dark, &compositor)?;
                        redraw(&open, &fonts, scale, dark)?;
                    }
                    VK_RETURN | VK_SPACE | VK_RIGHT => {
                        if let Some(target @ (Hit::Row(i) | Hit::Button(i, _))) = open.hover {
                            if key == VK_RIGHT && !matches!(open.page.rows[i], Row::Page { .. }) {
                                continue;
                            }
                            if let Some(id) = act(&mut open, target, &mut stack) {
                                if id >= FLYOUT {
                                    match flyout(owner, &open, i, id - FLYOUT, build, toggle)? {
                                        0 if closed_outside(&open) => break 'events,
                                        0 => {
                                            redraw(&open, &fonts, scale, dark)?;
                                            continue;
                                        }
                                        id => {
                                            picked = id;
                                            break 'events;
                                        }
                                    }
                                }
                                picked = id;
                                break 'events;
                            }
                            let entered = matches!(open.page.rows[i], Row::Page { .. });
                            show_page(&mut open, fresh(build, *stack.last().unwrap()), &fonts, scale, dark, &compositor)?;
                            open.hover = if entered { None } else { Some(target).filter(|&h| still_there(&open.page, h)) };
                            redraw(&open, &fonts, scale, dark)?;
                        }
                    }
                    _ => {}
                }
                continue;
            }
            _ => {}
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    crate::MENU_OPEN.set(false);
    LISTEN.set(None);
    OPEN_PANEL.store(0, std::sync::atomic::Ordering::Relaxed);
    let hwnd = open.surface.hwnd;
    PINNED.with(|p| p.borrow_mut().retain(|(h, _, _)| *h != hwnd));
    if let Some(hook) = hook {
        unsafe {
            let _ = UnhookWindowsHookEx(hook);
        }
    }
    if let Some((_, text)) = &open.typed {
        TYPED.with(|t| *t.borrow_mut() = text.clone());
    }
    unsafe {
        // The shadow owns the panel's window: destroying it takes both.
        let _ = DestroyWindow(open.surface.shadow.hwnd);
    }
    Ok(picked)
}

const REFRESH_TIMER: usize = 1;

/// Whether `hit` still names something to act on in `page` (after it was built again).
fn still_there(page: &Page, hit: Hit) -> bool {
    match hit {
        Hit::Back => page.title.is_some(),
        Hit::Pin => PIN_NOW.get().is_some(),
        Hit::Row(i) => page.rows.get(i).is_some_and(|r| actionable(r) && !matches!(r, Row::Buttons(_))),
        Hit::Button(i, k) => matches!(page.rows.get(i), Some(Row::Buttons(b)) if k < b.len()),
        Hit::Dismiss(i) => page.rows.get(i).is_some_and(actionable),
    }
}

/// What the keyboard selects on line `i`: the line, or its main button.
fn keyboard_hit(page: &Page, i: usize) -> Hit {
    match &page.rows[i] {
        Row::Buttons(buttons) => Hit::Button(i, buttons.iter().position(|b| b.primary).unwrap_or(0)),
        _ => Hit::Row(i),
    }
}

/// After the text of a live field changed: keeps the text for `typed`, builds the page again and
/// highlights its first line after the field, so Enter picks it.
fn rebuild_live(
    open: &mut Open,
    build: &mut dyn FnMut(usize) -> Page,
    n: usize,
    fonts: &Fonts,
    scale: f32,
    dark: bool,
    compositor: &windows::UI::Composition::Compositor,
) -> Result<()> {
    if let Some((_, text)) = &open.typed {
        TYPED.with(|t| *t.borrow_mut() = text.clone());
    }
    show_page(open, fresh(build, n), fonts, scale, dark, compositor)?;
    let field = open.page.rows.iter().position(|r| matches!(r, Row::Input { .. }));
    open.hover = field.and_then(|f| (f + 1..open.page.rows.len()).find(|&i| actionable(&open.page.rows[i]))).map(|i| keyboard_hit(&open.page, i));
    redraw(open, fonts, scale, dark)
}

/// Replaces the page shown, resizing the panel (from its top-left corner) to the new one.
fn show_page(open: &mut Open, page: Page, fonts: &Fonts, scale: f32, dark: bool, compositor: &windows::UI::Composition::Compositor) -> Result<()> {
    let _ = dark;
    let layout = APP.with(|app| lay_out(&page, app.borrow().as_ref().unwrap().painter.dwrite(), fonts, scale));
    let (w, h) = (layout.width as i32, layout.height as i32);
    if (w, h) != (open.layout.width as i32, open.layout.height as i32) {
        // Below a point it grows down from its top-left corner; above one, up from its anchor.
        let (x, y) = match open.anchor {
            Anchor::Below(_) | Anchor::Beside(..) => {
                let mut rect = RECT::default();
                unsafe { GetWindowRect(open.surface.hwnd, &mut rect)? };
                fit(POINT { x: rect.left, y: rect.top }, w, h)
            }
            above => place(above, w, h),
        };
        open.surface.place_window(x, y, w, h, open.surface.radius.get(), true)?;
        open.drawing = APP.with(|app| app.borrow().as_ref().unwrap().painter.surface(w as f32, h as f32))?;
        open.content.SetSize(Vector2 { X: w as f32, Y: h as f32 })?;
        open.content.SetBrush(&compositor.CreateSurfaceBrushWithSurface(&open.drawing)?)?;
    }
    // A new page's field starts from its own text; the same field (a refresh) keeps what was typed.
    let field = input_of(&page);
    if field.as_ref().map(|f| f.0) != open.typed.as_ref().map(|t| t.0) {
        open.typed = field;
    }
    open.page = page;
    open.dismiss = take_dismissible();
    open.choices = take_choices();
    open.stay = take_staying();
    open.live = take_live();
    open.layout = layout;
    open.hover = None;
    Ok(())
}

/// Whether the panel beside a menu was just closed by a click outside the menu too: the menu
/// closes with it.
fn closed_outside(open: &Open) -> bool {
    if !just_closed_by_click() {
        return false;
    }
    let mut at = POINT::default();
    let mut rect = RECT::default();
    unsafe {
        let _ = GetCursorPos(&mut at);
        let _ = GetWindowRect(open.surface.hwnd, &mut rect);
    }
    !(at.x >= rect.left && at.x < rect.right && at.y >= rect.top && at.y < rect.bottom)
}

fn redraw(open: &Open, fonts: &Fonts, scale: f32, dark: bool) -> Result<()> {
    APP.with(|app| {
        let app = app.borrow();
        let Some(app) = app.as_ref() else { return Ok(()) };
        paint(&app.painter, &open.drawing, &open.page, &open.layout, fonts, scale, dark, open.hover, open.typed.as_ref().map(|t| t.1.as_str()), &open.dismiss)
    })
}

/// `at` moved so a `w` x `h` panel stays inside its screen's work area.
fn fit(at: POINT, w: i32, h: i32) -> (i32, i32) {
    unsafe {
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return (at.x, at.y);
        }
        let area = info.rcWork;
        let x = at.x.min(area.right - w - 8).max(area.left + 8);
        let y = at.y.min(area.bottom - h - 8).max(area.top + 8);
        (x, y)
    }
}
