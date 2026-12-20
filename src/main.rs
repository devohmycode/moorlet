//! Moorlet: a frosted top bar and dock drawn the way Glassline draws its surfaces.
//!
//! Each surface is a popup window without a redirection bitmap, so DWM shows only its
//! composition tree. Its glass plate is a container clipped to a rounded rectangle holding,
//! from back to front:
//!   1. a sprite painted with the HostBackdropBrush: what lies behind the window, blurred by DWM;
//!   2. a sprite painted with a translucent colour: the tint that sets how "solid" the glass looks;
//!   3. a shape drawing a one-pixel light edge.
//! Content sits above the plate, unclipped: the dock's icons rise out of it when magnified.
//! A second window just behind each plate carries its drop shadow (see `shadow`).
//!
//! The dock's window is larger than its plate at rest, so the plate can widen as the wave
//! spreads the icons apart; a window region limits what shows and takes the mouse to the plate
//! (and, while the wave is up, to the band above it where magnified icons rise).
//!
//! Keys (with a surface focused): 1 to 5 glass level, T dark or light tint,
//! Up and Down blur off or on (quit from the logo's panel). Drag a surface by its edges to move it;
//! sweep the dock's icons for the wave and their names, click one to open the application.

#![windows_subsystem = "windows"]

mod apps;
mod bar;
mod http;
mod hw;
mod icons;
mod dock_icons;
mod desktop_icons;
mod dock_anchor;
mod single;
mod clock;
mod vistalet;
mod winkey;
mod vistalet_window;
mod running;
mod settings;
mod shadow;
mod devices;
mod sampler;
mod notifications;
mod tray;
mod weather;
mod media;
mod ai;
mod panel;
mod network;
mod trayuia;
mod sound;
mod power;
mod brightness;
mod nightlight;
mod monitors;
mod brands;
mod ai_settings;
mod providers;
mod sqlite;
mod disks;
mod preview;
mod alerts;
mod layout;
mod recent;
mod speedtest;
mod calendar;
mod bars;
mod timer;
mod taskbar;
mod perf;
mod shortcuts;
mod autostart;
mod fullscreen;
mod profiles;
mod drop;
mod launcher;
mod update;
mod stack;
mod calc;
mod clipboard;
mod desktops;
mod activities;
mod tools;
mod shelf;
mod archive;
mod convert;
mod share;
mod search;
mod notes;
mod snippets;
mod reminders;
mod translate;
mod breaks;
mod oauth;
mod mail;
mod feeds;
mod agenda;
mod visualizer;
mod theme;
mod calculator;
mod secure;
mod dates;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::time::{Duration, Instant};

use windows::Foundation::TimeSpan;
use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{
    CreateRectRgn, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient,
    SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{ABN_POSCHANGED, DragAcceptFiles, DragFinish, HDROP, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::{Vector2, Vector3};

/// The five steps of Glassline's Glass setting, as the opacity of the tint over the blur.
/// Solid also hides the blur.
const LEVELS: [(&str, f32); 5] = [
    ("Glassy", 0.18),
    ("Medium", 0.32),
    ("Recommended", 0.48),
    ("Almost solid", 0.86),
    ("Solid", 1.0),
];

const DARK_TINT: Color = Color { A: 255, R: 0x20, G: 0x24, B: 0x28 };
const LIGHT_TINT: Color = Color { A: 255, R: 0xF2, G: 0xF2, B: 0xF2 };
const LIGHT_INK: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.96, g: 0.96, b: 0.97, a: 1.0 };
const DARK_INK: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.08, g: 0.09, b: 0.10, a: 1.0 };
/// The open-app dot: light on the dark tint, dark on the light one.
const LIGHT_DOT: Color = Color { A: 0xE6, R: 0xF5, G: 0xF5, B: 0xF7 };
const DARK_DOT: Color = Color { A: 0xD0, R: 0x14, G: 0x16, B: 0x1A };
/// The line between pinned and other open applications.
const LIGHT_SEPARATOR: Color = Color { A: 0x60, R: 0xFF, G: 0xFF, B: 0xFF };
const DARK_SEPARATOR: Color = Color { A: 0x50, R: 0x00, G: 0x00, B: 0x00 };

/// The dock's right-click menu commands.
const CMD_OPEN: usize = 1;
const CMD_SHOW: usize = 2;
const CMD_NEW_WINDOW: usize = 3;
const CMD_PIN: usize = 4;
const CMD_UNPIN: usize = 5;
const CMD_REVEAL: usize = 6;
const CMD_QUIT: usize = 7;
/// Keep a folder of the user's choice in the dock.
const CMD_ADD_FOLDER: usize = 8;
/// The application's icon in the dock: a picture to choose, its own icon, or the series' again.
const CMD_ICON: usize = 9;
const CMD_ICON_OWN: usize = 10;
const CMD_ICON_RESET: usize = 11;
/// A file the application opened lately: this plus its index in the list shown.
const CMD_RECENT: usize = 800;
/// How many of those the menu shows at most.
const RECENT_SHOWN: usize = 6;

/// The dock's timer that refreshes the open-app dots.
const RUNNING_TIMER: usize = 1;
/// The dock's one-shot timer that shrinks its region and shadow once the wave has settled.
const SETTLE_TIMER: usize = 2;
/// The dock's timer that watches the pointer for automatic hiding.
const AUTOHIDE_TIMER: usize = 3;
/// The dock's one-shot timer that hides its windows once it has slid away.
const HIDDEN_TIMER: usize = 4;
/// The bar's timer that reads the clock and the status icons again.
const BAR_TIMER: usize = 5;
/// The audio visualizer's bars on the bar (see `visualizer`).
const VISUALIZER_TIMER: usize = 31;
/// The dock's timer that shows and hides the previews of an application's windows.
const PREVIEW_TIMER: usize = 6;
/// The bar's one-shot timer that picks a held item up, to move it.
const HOLD_TIMER: usize = 7;
/// Looks whether the floating bars hide or come back (see `bars::autohide_tick`).
const BAR_HIDE_TIMER: usize = 8;
/// A bar narrowed to its logo has finished narrowing (see `bars::on_folded`).
const FOLDED_TIMER: usize = 9;
/// The bar's one-shot timer that gives new desktop shortcuts their icon once the desktop settled.
const DESKTOP_TIMER: usize = 32;
/// How long the desktop must stay calm before then, in milliseconds.
const DESKTOP_SETTLE_MS: u32 = 1000;

/// Automatic hiding: how often the pointer is checked, how long it must stay away before the dock
/// slides down, how far around the dock still counts as on it, how long the slide takes, and how
/// close to the screen's bottom edge the pointer must come to bring the dock back.
const AUTOHIDE_POLL_MS: u32 = 60;
const AUTOHIDE_MARGIN: i32 = 12;
const SLIDE_MS: u64 = 220;
const REVEAL_EDGE: i32 = 2;

/// Sent once after TrackMouseEvent(TME_LEAVE) when the pointer leaves the client area.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// The wave: the icon under the pointer grows to `DockGeometry::peak` times its size (the user's
/// `dock_magnify`), and the growth fades out over `WAVE_REACH` icon cells on each side, along
/// half a cosine.
const WAVE_REACH: f32 = 2.6;
/// Animation times: the wave rising as the pointer enters, settling as it leaves. In between it
/// follows the pointer at once (see `Wave`).
const RISE_MS: u64 = 140;
const SETTLE_MS: u64 = 200;

const PLATE_CLASS: PCWSTR = w!("MoorletWindow");
const TIP_CLASS: PCWSTR = w!("MoorletTip");
const PANEL_CLASS: PCWSTR = w!("MoorletPanel");
const BAR: usize = 0;
const DOCK: usize = 1;

/// One glass surface: its window, its shadow and the composition objects it changes later.
struct Surface {
    hwnd: HWND,
    shadow: shadow::Shadow,
    _target: DesktopWindowTarget,
    /// The window's root, unclipped: content goes here.
    root: ContainerVisual,
    /// The glass, clipped to `clip`.
    plate_root: ContainerVisual,
    clip: CompositionRoundedRectangleGeometry,
    edge: CompositionRoundedRectangleGeometry,
    radius: Cell<f32>,
    /// Where the plate is (or is going) inside the window: x, y, width, height in pixels.
    plate: Cell<(f32, f32, f32, f32)>,
    /// Slid away by the dock's automatic hiding: its windows stay hidden until it comes back.
    hidden: Cell<bool>,
    /// For a plate that moves and grows inside its window (the dock's): the plate at rest. The
    /// shadow window then covers the whole window, with a hole the size of that plate, and its
    /// shadow follows the plate in step instead of being moved window and all.
    around: Cell<Option<(f32, f32, f32, f32)>>,
    backdrop: SpriteVisual,
    tint: SpriteVisual,
    tint_brush: CompositionColorBrush,
}

impl Surface {
    /// Puts the plate at (`x`, `y`) inside the window, `w` x `h`; animated over `ms` when given a compositor.
    fn set_plate(&self, x: f32, y: f32, w: f32, h: f32, motion: Option<(&Compositor, u64)>) -> Result<()> {
        self.plate.set((x, y, w, h));
        // Composition refuses a negative radius.
        let r = self.radius.get().max(0.5);
        self.clip.SetCornerRadius(Vector2 { X: r, Y: r })?;
        self.edge.SetCornerRadius(Vector2 { X: r - 0.5, Y: r - 0.5 })?;
        let offset = Vector3 { X: x, Y: y, Z: 0.0 };
        let size = Vector2 { X: w, Y: h };
        let edge_size = Vector2 { X: w - 1.0, Y: h - 1.0 };
        match motion {
            None => {
                self.plate_root.SetOffset(offset)?;
                self.plate_root.SetSize(size)?;
                self.clip.SetSize(size)?;
                self.edge.SetSize(edge_size)?;
            }
            Some((c, ms)) => {
                animate_v3(c, &self.plate_root.cast()?, "Offset", offset, ms)?;
                animate_v2(c, &self.plate_root.cast()?, "Size", size, ms)?;
                animate_v2(c, &self.clip.cast()?, "Size", size, ms)?;
                animate_v2(c, &self.edge.cast()?, "Size", edge_size, ms)?;
            }
        }
        if self.around.get().is_some() {
            self.shadow.follow((x, y, w, h), r, motion)?;
        }
        Ok(())
    }

    /// The plate's rectangle on screen: x, y, width, height.
    fn plate_on_screen(&self) -> Option<(i32, i32, i32, i32)> {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut rect).ok()? };
        let (x, y, w, h) = self.plate.get();
        Some((rect.left + x.round() as i32, rect.top + y.round() as i32, w.round() as i32, h.round() as i32))
    }

    /// Fits the shadow window to the plate where it now is.
    fn sync_shadow(&self) -> Result<()> {
        if let Some(rest) = self.around.get() {
            let mut rect = RECT::default();
            unsafe { GetWindowRect(self.hwnd, &mut rect)? };
            let window = (rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top);
            return self.shadow.place_around(window, rest, self.plate.get(), self.radius.get(), !self.hidden.get());
        }
        match self.plate_on_screen() {
            Some((x, y, w, h)) => self.shadow.place(x, y, w, h, self.radius.get(), !self.hidden.get()),
            None => Ok(()),
        }
    }

    /// For a surface whose plate fills its window (the tooltip): moves and sizes both, and the shadow.
    fn place_window(&self, x: i32, y: i32, w: i32, h: i32, radius: f32, visible: bool) -> Result<()> {
        self.radius.set(radius);
        self.set_plate(0.0, 0.0, w as f32, h as f32, None)?;
        // The shadow first: the plate, which it owns, then stays above it.
        self.shadow.place(x, y, w, h, radius, visible)?;
        let show = if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | show) }
    }
}

/// The dock's measures for its current icons, in pixels.
struct DockGeometry {
    icon: f32,
    gap: f32,
    pad: f32,
    dot: f32,
    radius: f32,
    /// The plate's width at rest, and its height.
    rest_w: f32,
    plate_h: f32,
    /// The window: wide enough for the widest wave, tall enough for the highest icon.
    win_w: f32,
    win_h: f32,
    /// Each icon's centre at rest, in window pixels.
    rest_centres: Vec<f32>,
    /// The last pinned icon, when open applications that are not pinned follow it after a separator
    /// (which widens that one gap to two).
    separator_after: Option<usize>,
    /// The room at the plate's right end for the bar that shows the desktop (0: none).
    tail: f32,
    /// How many times its size the icon under the pointer grows to (1: not at all).
    peak: f32,
}

impl DockGeometry {
    /// For `n` icons of `size` pixels at 100 %: the gaps, padding and corners keep their
    /// proportions to the icons (12, 14 and 22 pixels for 48-pixel icons). The icon under the
    /// pointer grows to `magnify` percent of its size.
    fn new(scale: f32, size: u32, magnify: u32, n: usize, separator_after: Option<usize>, desktop: bool) -> Self {
        let px = |v: f32| (v * scale).round();
        let peak = magnify.clamp(settings::DOCK_MAGNIFY_MIN, settings::DOCK_MAGNIFY_MAX) as f32 / 100.0;
        let k = size as f32 / 48.0;
        let (icon, gap, pad) = (px(size as f32), px(12.0 * k), px(14.0 * k));
        let count = n.max(1) as f32;
        let extra = if separator_after.is_some() { gap } else { 0.0 };
        let tail = if desktop { px(10.0 * k) } else { 0.0 };
        let rest_w = count * icon + (count - 1.0) * gap + 2.0 * pad + extra + tail;
        let plate_h = icon + 2.0 * pad;
        // The widest wave adds about (peak - 1) x reach icons in all; the highest icon rises (peak - 1) icons.
        let win_w = (rest_w + icon * (peak - 1.0) * WAVE_REACH + 2.0 * gap).ceil();
        let win_h = (plate_h + icon * (peak - 1.0) + px(4.0)).ceil();
        let mut rest_centres = Vec::with_capacity(n);
        let mut x = (win_w - rest_w) / 2.0 + pad;
        for i in 0..n {
            rest_centres.push(x + icon / 2.0);
            x += icon + gap;
            if separator_after == Some(i) {
                x += gap;
            }
        }
        DockGeometry { icon, gap, pad, dot: px(5.0), radius: px(22.0 * k), rest_w, plate_h, win_w, win_h, rest_centres, separator_after, tail, peak }
    }
    fn cell(&self) -> f32 {
        self.icon + self.gap
    }
    fn plate_y(&self) -> f32 {
        self.win_h - self.plate_h
    }
    /// Where icon `i`'s centre is at rest, in window pixels.
    fn rest_centre(&self, i: usize) -> f32 {
        self.rest_centres[i]
    }
}

/// An application on the dock: what it opens, its name, its visuals, and where it now is.
struct DockIcon {
    /// An executable's path, or `shell:AppsFolder\<AUMID>` for a packaged application.
    path: String,
    name: String,
    /// The key it is matched to open windows by (see `running::item_key`).
    key: String,
    visual: SpriteVisual,
    dot: ShapeVisual,
    /// The red count at its top-right corner: the notifications the centre keeps for it.
    badge: SpriteVisual,
    /// The count `badge` shows (0: hidden).
    badges: u32,
    running: bool,
    pinned: bool,
    /// Its current centre and top, in window pixels (targets of any running animation).
    centre: f32,
    top: f32,
    /// When its application asked for attention, and when it last bounced; none once it is in front.
    attention: Option<(Instant, Instant)>,
}

/// The name shown above the hovered icon: a small glass plate and the label sprite inside it.
struct Tooltip {
    surface: Surface,
    label: SpriteVisual,
    size: (i32, i32),
}

struct App {
    compositor: Compositor,
    painter: icons::IconPainter,
    scale: f32,
    /// The bottom of the main screen's work area when the dock last looked (see
    /// `follow_work_area`).
    work_bottom: i32,
    /// The dock clock's hands, while the clock is shown.
    clock: Option<clock::Clock>,
    surfaces: Vec<Surface>,
    geometry: DockGeometry,
    icons: Vec<DockIcon>,
    /// Pinned applications (full paths), in dock order, as saved.
    pinned: Vec<String>,
    /// Open applications that are not pinned (full paths), shown after the separator, in the order they opened.
    unpinned: Vec<String>,
    /// Icon surfaces and display names already made, by lower-case path.
    icon_cache: HashMap<String, CompositionDrawingSurface>,
    name_cache: HashMap<String, String>,
    /// The thin line between pinned and other open applications.
    separator: SpriteVisual,
    separator_brush: CompositionColorBrush,
    /// The bar at the dock's right end that shows the desktop (see `DockGeometry::tail`).
    desktop_bar: SpriteVisual,
    /// Shared by every open-app dot, so the tint switch recolours them all at once.
    dot_brush: CompositionColorBrush,
    tip: Tooltip,
    /// The previews of an open application's windows, above its icon.
    preview: preview::Preview,
    wave: Wave,
    hovered: Option<usize>,
    /// Since when the wave is up (the pointer on the dock); None at rest.
    wave_since: Option<Instant>,
    tracking_leave: bool,
    /// The bar's content: drawn into one surface, redrawn when its status or hover changes.
    bar_surface: CompositionDrawingSurface,
    bar_content: SpriteVisual,
    /// Moorlet's options, as saved.
    settings: settings::Settings,
    /// The full-width bar is registered with Windows as an app bar, which keeps the strip for it.
    appbar: bool,
    bar_status: bar::Status,
    /// Everything read for the bar, before the main bar's choices leave parts out: the other
    /// screens' own bars start from it.
    bar_raw: bar::Status,
    bar_cells: Vec<bar::Cell>,
    bar_hover: Option<bar::Item>,
    bar_tracking: bool,
    /// The application in front, as (key, dock item), named on the bar; `None` for the desktop.
    front_app: Option<(String, String)>,
    /// The notification-area applications on the bar, and their icons over the bar's cells.
    tray_apps: Vec<tray::TrayApp>,
    tray_visuals: Vec<SpriteVisual>,
    /// The bars on the other screens, when the bar is on every screen (see `bars`).
    extra_bars: Vec<bars::ExtraBar>,
    /// Counts the bar's seconds: the notification-area list is read again every few.
    bar_ticks: u32,
    /// The colour of the maximized window in front, which the bar wears; `None` for its own tint.
    bar_match: Option<Color>,
    /// The glass's tint is dark (see `Settings::tint`).
    dark: bool,
    /// The dock slides away when the pointer leaves it, and comes back at the screen's bottom edge.
    autohide: bool,
    /// The dock was hidden because a window in front covers its screen; it comes back when that ends.
    dock_fullscreen: bool,
    /// When the pointer was last on (or near) the dock.
    pointer_seen: Instant,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// A dock menu is open: the dock must not slide away under it.
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
    /// The window in front at the last automatic-hiding check, to notice another one coming forward.
    static LAST_FRONT: Cell<isize> = const { Cell::new(0) };
    /// The bar item whose panel was opened last.
    static LAST_PANEL_ITEM: Cell<Option<bar::Item>> = const { Cell::new(None) };
    /// Where the next bar panel opens instead, above that point: the logo menu opened from the dock.
    static PANEL_ABOVE: Cell<Option<POINT>> = const { Cell::new(None) };
    /// The applications quit from the dock's menu (by key), and when: the dock drops their icon
    /// as soon as their windows are gone, even while the pointer is on it.
    static QUITTING: std::cell::RefCell<Vec<(String, Instant)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// How long an application quit from the dock is waited for before the dock forgets it.
const QUIT_WAIT: Duration = Duration::from_secs(15);

fn main() -> Result<()> {
    // A restart (see `restart`) names the previous run, which must be gone before this one owns the screen's strip, the shortcuts and the taskbar.
    let args: Vec<String> = std::env::args().collect();
    let after = profiles::after_pid(&args);
    if let Some(pid) = after {
        wait_for_exit(pid);
    }
    // One Moorlet at a time: another already running (the installed copy, or a build) keeps
    // the screen.
    let Some(_instance) = single::claim(after.is_some()) else {
        if after.is_none() {
            unsafe { MessageBoxW(None, w!("Moorlet est déjà ouvert."), w!("Moorlet"), MB_OK | MB_ICONINFORMATION | MB_TOPMOST) };
        }
        return Ok(());
    };
    // A panic must not leave the user without a taskbar.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        taskbar::restore_if_hidden();
        previous_hook(info);
    }));
    let _ = TASKBAR_CREATED.set(taskbar::created_message());
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        RoInitialize(RO_INIT_SINGLETHREADED)?;
    }
    // Windows.UI.Composition needs a dispatcher queue on the thread that owns the compositor.
    let _queue: DispatcherQueueController = unsafe {
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        })?
    };
    let compositor = Compositor::new()?;
    register_class(PLATE_CLASS, Some(wndproc))?;
    register_class(TIP_CLASS, Some(tip_wndproc))?;
    register_class(preview::CLASS, Some(preview::wndproc))?;
    register_class(PANEL_CLASS, Some(panel::wndproc))?;
    shadow::register_class()?;

    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let px = |v: f32| (v * scale).round();
    let mut work = RECT::default();
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))?;
    }
    let centre = (work.left + work.right) / 2;

    // The bar: its plate fills its window.
    let (bar_w, bar_h) = (px(760.0) as i32, px(40.0) as i32);
    let bar_rect = (centre - bar_w / 2, work.top + px(14.0) as i32, bar_w, bar_h);
    let bar = create_surface(&compositor, PLATE_CLASS, w!("Moorlet bar"), bar_rect, (0.0, 0.0, bar_w as f32, bar_h as f32), px(12.0), scale, 1.0, true)?;

    // The dock: created empty at its starting place, then filled by `sync_dock`, which rebuilds it
    // whenever the pinned or open applications change.
    let painter = icons::IconPainter::new(&compositor)?;

    // The bar's content: one surface over its whole plate, above the glass.
    let bar_surface = painter.surface(bar_w as f32, bar_h as f32)?;
    let bar_content = compositor.CreateSpriteVisual()?;
    bar_content.SetSize(Vector2 { X: bar_w as f32, Y: bar_h as f32 })?;
    bar_content.SetBrush(&compositor.CreateSurfaceBrushWithSurface(&bar_surface)?)?;
    bar.root.Children()?.InsertAtTop(&bar_content)?;
    let bar_hwnd = bar.hwnd;
    let saved = settings::load();
    let geometry = DockGeometry::new(scale, saved.dock_icon, saved.dock_magnify, 1, None, false);
    let dock_rect = (
        centre - geometry.win_w as i32 / 2,
        work.bottom - px(18.0) as i32 - geometry.win_h as i32,
        geometry.win_w as i32,
        geometry.win_h as i32,
    );
    let rest_plate = ((geometry.win_w - geometry.rest_w) / 2.0, geometry.plate_y(), geometry.rest_w, geometry.plate_h);
    let dock = create_surface(&compositor, PLATE_CLASS, w!("Moorlet dock"), dock_rect, rest_plate, geometry.radius, scale, 1.0, true)?;
    let dot_brush = compositor.CreateColorBrushWithColor(LIGHT_DOT)?;
    let separator_brush = compositor.CreateColorBrushWithColor(LIGHT_SEPARATOR)?;
    let separator = compositor.CreateSpriteVisual()?;
    separator.SetBrush(&separator_brush)?;
    separator.SetOpacity(0.0)?;
    dock.root.Children()?.InsertAtTop(&separator)?;
    let desktop_bar = compositor.CreateSpriteVisual()?;
    desktop_bar.SetBrush(&separator_brush)?;
    desktop_bar.SetOpacity(0.0)?;
    dock.root.Children()?.InsertAtTop(&desktop_bar)?;

    // The tooltip: hidden until an icon is hovered; its size follows the name it shows.
    let tip_surface = create_surface(&compositor, TIP_CLASS, w!("Moorlet tooltip"), (0, 0, 80, 30), (0.0, 0.0, 80.0, 30.0), px(9.0), scale, 0.45, false)?;
    let label = compositor.CreateSpriteVisual()?;
    tip_surface.root.Children()?.InsertAtTop(&label)?;

    let preview = preview::Preview::new(&compositor, scale)?;
    let wave = Wave::new(&compositor)?;
    let dock_hwnd = dock.hwnd;
    // Files dropped on the dock arrive as WM_DROPFILES.
    unsafe { DragAcceptFiles(dock_hwnd, true) };
    // Files dropped on the bar go to the file shelf (see `shelf`).
    unsafe { DragAcceptFiles(bar.hwnd, true) };
    APP.with(|app| {
        *app.borrow_mut() = Some(App {
            compositor,
            painter,
            scale,
            surfaces: vec![bar, dock],
            geometry,
            icons: Vec::new(),
            pinned: apps::load_pinned(),
            unpinned: Vec::new(),
            icon_cache: HashMap::new(),
            name_cache: HashMap::new(),
            separator,
            separator_brush,
            desktop_bar,
            dot_brush,
            tip: Tooltip { surface: tip_surface, label, size: (0, 0) },
            preview,
            wave,
            hovered: None,
            wave_since: None,
            tracking_leave: false,
            bar_surface,
            bar_content,
            settings: settings::load(),
            appbar: false,
            bar_status: bar::Status::default(),
            bar_raw: bar::Status::default(),
            bar_cells: Vec::new(),
            bar_hover: None,
            bar_tracking: false,
            front_app: None,
            tray_apps: Vec::new(),
            tray_visuals: Vec::new(),
            extra_bars: Vec::new(),
            bar_ticks: 0,
            bar_match: None,
            dark: tint_is_dark(&settings::load().tint),
            autohide: true,
            dock_fullscreen: false,
            work_bottom: work.bottom,
            clock: None,
            // A moment to see the dock at start before it first slides away.
            pointer_seen: Instant::now() + Duration::from_millis(1500),
        });
    });
    apply_look(false)?;
    APP.with(|app| {
        if let Some(app) = app.borrow().as_ref() {
            ai_settings::apply(&app.settings);
        }
    });
    devices::start();
    notifications::start();
    calendar::start();
    launcher::start();
    let update_on = APP.with(|app| app.borrow().as_ref().map(|a| a.settings.update_check).unwrap_or(true));
    update::start(update_on);
    notifications::unveil_centre();
    let (place, use_location) =
        APP.with(|app| app.borrow().as_ref().map(|a| (a.settings.weather_place.clone(), a.settings.weather_use_location)).unwrap_or((None, true)));
    weather::set_use_location(use_location);
    weather::start(place);
    media::start();
    let ai_on = APP.with(|app| app.borrow().as_ref().map(|a| a.settings.ai_usage).unwrap_or(true));
    ai::set_enabled(ai_on);
    ai::start();
    APP.with(|app| {
        if let Some(app) = app.borrow_mut().as_mut() {
            let full = app.settings.bar_full_width;
            if let Err(e) = set_bar_mode(app, full) {
                eprintln!("bar: {e}");
            }
            apply_taskbar(&mut app.settings);
            apply_hw_options(&app.settings);
            follow_work_area(app);
        }
    });
    autostart::refresh();
    register_shortcuts();
    watch_win_key();
    // The shortcuts put on the desktop while Moorlet was away take their icon too.
    sync_desktop_icons(false);
    watch_desktop();
    refresh_bar(true);
    // The clock and the status icons are read again every second; the bar redraws when they change.
    unsafe {
        SetTimer(Some(bar_hwnd), BAR_TIMER, 1000, None);
        SetTimer(Some(bar_hwnd), BAR_HIDE_TIMER, 100, None);
        // The visualizer's bars move faster than the clock (see `on_visualizer_tick`).
        SetTimer(Some(bar_hwnd), VISUALIZER_TIMER, 120, None);
    }
    visualizer::init();
    sync_dock(true, false);
    running::watch_foreground();
    let _ = SHELL_HOOK.set(unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) });
    unsafe {
        let _ = RegisterShellHookWindow(dock_hwnd);
    }
    clipboard::start(dock_hwnd);
    // The tools' background watches: break reminders, reminders, online accounts.
    breaks::start();
    agenda::start();
    theme::start();
    // Windows are opened and closed by other processes: look again every second.
    unsafe {
        SetTimer(Some(dock_hwnd), RUNNING_TIMER, 1000, None);
        SetTimer(Some(dock_hwnd), AUTOHIDE_TIMER, AUTOHIDE_POLL_MS, None);
        SetTimer(Some(dock_hwnd), PREVIEW_TIMER, 100, None);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Give the screen's top strip, and the taskbar, back to Windows.
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            remove_appbar(app);
            bars::release_all(app);
            dock_anchor::release();
            give_taskbar_back(&mut app.settings);
        }
        // Release the windows and composition surfaces now, while Direct3D is still whole: left to
        // the thread's end, they are released during the process's own shutdown, where Direct3D
        // raises an exception and Windows reports Moorlet as having crashed.
        if let Ok(mut app) = app.try_borrow_mut() {
            drop(app.take());
        }
    });
    Ok(())
}

/// The message Explorer sends when it starts again with a new taskbar (see `taskbar`).
static TASKBAR_CREATED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

/// The message Windows sends the dock's window for shell events, such as an application asking
/// for attention (see `on_shell_event`).
static SHELL_HOOK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

/// Hides Windows' taskbar when the user chose so; otherwise shows it again if a run that ended
/// badly left it hidden. Keeps in `options` the taskbar's setting to give back.
fn apply_taskbar(options: &mut settings::Settings) {
    let kept = if options.hide_taskbar {
        taskbar::hide(options.taskbar_state)
    } else {
        if options.taskbar_state.is_some() {
            taskbar::show(options.taskbar_state);
        }
        None
    };
    if kept != options.taskbar_state {
        options.taskbar_state = kept;
        settings::save(options);
    }
}

/// Keeps the dock on the screen's bottom edge when the work area's bottom moves (Windows' taskbar
/// hidden or shown, by Moorlet or by the user): a dock that sat near the old bottom moves by as
/// much; one the user dragged higher up stays where it is.
fn follow_work_area(app: &mut App) {
    let mut work = RECT::default();
    let mut rect = RECT::default();
    let dock = app.surfaces[DOCK].hwnd;
    unsafe {
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_err()
            || GetWindowRect(dock, &mut rect).is_err()
        {
            return;
        }
    }
    let before = std::mem::replace(&mut app.work_bottom, work.bottom);
    let shift = work.bottom - before;
    // Anchored, the dock takes its strip again (above Windows' taskbar, or down to the edge).
    if app.settings.dock_anchored {
        if shift != 0 {
            relay_dock(app);
        }
        return;
    }
    // Within this of the old bottom, the dock counts as sitting on it (its own margin is 18 px).
    let near = (60.0 * app.scale).round() as i32;
    if shift == 0 || rect.bottom < before - near {
        return;
    }
    unsafe {
        let _ = SetWindowPos(dock, None, rect.left, rect.top + shift, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Shows Windows' taskbar again as it was before Moorlet hid it, while keeping the user's choice
/// for the next run.
fn give_taskbar_back(options: &mut settings::Settings) {
    if options.taskbar_state.is_some() {
        taskbar::show(options.taskbar_state);
        options.taskbar_state = None;
        settings::save(options);
    }
}

/// The message Windows sends the full-width bar about its strip (another app bar moved, a
/// display changed).
const APPBAR_MESSAGE: u32 = WM_APP + 1;

/// Floats the bar below the screen's top edge, or spans it across the whole top edge and keeps
/// that strip from other windows; redraws its content at its new size.
fn set_bar_mode(app: &mut App, full_width: bool) -> Result<()> {
    // Turned off, no bar shows nor holds a strip.
    if !app.settings.bar_enabled {
        bars::turn_off(app);
        return Ok(());
    }
    let scale = app.scale;
    let px = |v: f32| (v * scale).round();
    let height = px(40.0) as i32;
    let screen = bars::main_screen(&app.settings);
    let (x, y, w, h, radius) = if full_width && app.settings.bar_autohide {
        // Hiding by itself, it leaves the strip to the windows, as Windows' taskbar does.
        remove_appbar(app);
        (screen.area.left, screen.area.top, screen.area.right - screen.area.left, height, 0.0)
    } else if full_width {
        let rect = claim_appbar(app, screen.area, height)?;
        (rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, 0.0)
    } else {
        remove_appbar(app);
        let width = app.settings.bar_width.map_or(BAR_WIDTH, |w| w as f32);
        floating_bar(scale, screen.work, None, px(width) as i32)
    };
    size_bar(app, x, y, w, h, radius)?;
    // The other screens' bars follow its kind and width.
    bars::arrange(app)
}

thread_local! {
    /// When a bar last asked Windows for its strip: the notices that follow are about it.
    static CLAIMED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The floating bar's width by default, and its narrowest, in pixels at 100 %.
const BAR_WIDTH: f32 = 760.0;
const BAR_MIN_WIDTH: f32 = 420.0;
/// How near its ends the pointer stretches the floating bar, in pixels at 100 %.
const BAR_EDGE: f32 = 6.0;

/// The floating bar's place in work area `work` for a width of `w` pixels (kept between its
/// narrowest and the work area's width), centred on `centre` or on the work area: x, y, width,
/// height and corner radius.
fn floating_bar(scale: f32, work: RECT, centre: Option<i32>, w: i32) -> (i32, i32, i32, i32, f32) {
    let px = |v: f32| (v * scale).round();
    let margin = px(14.0) as i32;
    let widest = (work.right - work.left - 2 * margin).max(1);
    let w = w.clamp((px(BAR_MIN_WIDTH) as i32).min(widest), widest);
    let centre = centre.unwrap_or((work.left + work.right) / 2);
    let x = (centre - w / 2).clamp(work.left + margin, work.right - margin - w);
    (x, work.top + margin, w, px(40.0) as i32, px(12.0))
}

/// Puts the bar there and redraws its content at that size.
fn size_bar(app: &mut App, x: i32, y: i32, w: i32, h: i32, radius: f32) -> Result<()> {
    bars::unfold_now(app, app.surfaces[BAR].hwnd);
    app.surfaces[BAR].place_window(x, y, w, h, radius, true)?;

    // The content surface takes the bar's new size.
    let surface = app.painter.surface(w as f32, h as f32)?;
    app.bar_content.SetSize(Vector2 { X: w as f32, Y: h as f32 })?;
    app.bar_content.SetBrush(&app.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
    app.bar_surface = surface;
    repaint_bar(app);
    Ok(())
}

/// Registers the bar as an app bar along the top of the screen whose whole area is `area` (once)
/// and asks Windows for the strip; returns the strip Windows grants.
fn claim_appbar(app: &mut App, area: RECT, height: i32) -> Result<RECT> {
    let hwnd = app.surfaces[BAR].hwnd;
    bars::claim_strip(hwnd, &mut app.appbar, area, height).ok_or_else(|| Error::new(E_FAIL, "Windows refused the app bar"))
}

/// Gives the top strip back to Windows, if the bar holds it.
fn remove_appbar(app: &mut App) {
    let hwnd = app.surfaces[BAR].hwnd;
    bars::release_strip(hwnd, &mut app.appbar);
}

/// Windows says the app bars' places changed: take the strip again.
fn on_appbar_message(wparam: WPARAM) {
    if wparam.0 as u32 != ABN_POSCHANGED {
        return;
    }
    // Moorlet's own bars moving their strips tell each other: not again for that.
    if CLAIMED.get().is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
        return;
    }
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
            && app.appbar
        {
            let _ = set_bar_mode(app, true);
        }
    });
}

fn register_class(name: PCWSTR, proc: WNDPROC) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: proc,
            hInstance: instance.into(),
            lpszClassName: name,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_thread());
        }
    }
    Ok(())
}

/// Creates a window at `window` (x, y, w, h on screen) with a glass plate at `plate` (x, y, w, h inside
/// the window), and the plate's shadow. `shadow_strength` scales the shadow; `visible` shows them now.
#[allow(clippy::too_many_arguments)]
fn create_surface(
    compositor: &Compositor,
    class: PCWSTR,
    title: PCWSTR,
    window: (i32, i32, i32, i32),
    plate: (f32, f32, f32, f32),
    radius: f32,
    scale: f32,
    shadow_strength: f32,
    visible: bool,
) -> Result<Surface> {
    let (x, y, w, h) = window;
    let (px_, py, pw, ph) = plate;
    // The shadow comes first: it owns the plate's window, which Windows then keeps above it.
    let shadow = shadow::create(
        compositor,
        x + px_.round() as i32,
        y + py.round() as i32,
        pw.round() as i32,
        ph.round() as i32,
        radius,
        scale,
        shadow_strength,
        visible,
    )?;
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let mut ex_style = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST;
        if class == TIP_CLASS || class == preview::CLASS {
            ex_style |= WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        }
        if class == PANEL_CLASS {
            ex_style |= WS_EX_TOOLWINDOW;
        }
        // No redirection bitmap: the window has no GDI surface, only the composition tree is drawn.
        let hwnd = CreateWindowExW(ex_style, class, title, WS_POPUP, x, y, w, h, Some(shadow.hwnd), None, Some(instance.into()), None)?;

        // The same three attributes Glassline sets on every surface.
        let no_round = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &no_round as *const _ as *const _, size_of_val(&no_round) as u32)?;
        let no_border: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE
        DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &no_border as *const _ as *const _, 4)?;
        let use_host_backdrop = BOOL(1);
        DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &use_host_backdrop as *const _ as *const _, 4)?;

        let interop: ICompositorDesktopInterop = compositor.cast()?;
        let target = interop.CreateDesktopWindowTarget(hwnd, false)?;
        let root = compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;

        // The plate: a container clipped to a rounded rectangle; its children fill it.
        let plate_root = compositor.CreateContainerVisual()?;
        let clip = compositor.CreateRoundedRectangleGeometry()?;
        plate_root.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip)?)?;

        // 1. The blurred backdrop, straight from DWM: no effect brush in between.
        let backdrop = compositor.CreateSpriteVisual()?;
        backdrop.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        backdrop.SetBrush(&compositor.CreateHostBackdropBrush()?)?;

        // 2. The tint, whose opacity is the glass level.
        let tint_brush = compositor.CreateColorBrushWithColor(DARK_TINT)?;
        let tint = compositor.CreateSpriteVisual()?;
        tint.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        tint.SetBrush(&tint_brush)?;

        // 3. A thin light edge, inset half a pixel so the stroke stays inside the clip.
        let edge = compositor.CreateRoundedRectangleGeometry()?;
        edge.SetOffset(Vector2 { X: 0.5, Y: 0.5 })?;
        let edge_shape = compositor.CreateSpriteShapeWithGeometry(&edge)?;
        edge_shape.SetStrokeBrush(&compositor.CreateColorBrushWithColor(Color { A: 0x50, R: 255, G: 255, B: 255 })?)?;
        edge_shape.SetStrokeThickness(1.0)?;
        let edge_visual = compositor.CreateShapeVisual()?;
        edge_visual.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        edge_visual.Shapes()?.Append(&edge_shape)?;

        let glass = plate_root.Children()?;
        glass.InsertAtTop(&backdrop)?;
        glass.InsertAtTop(&tint)?;
        glass.InsertAtTop(&edge_visual)?;
        root.Children()?.InsertAtTop(&plate_root)?;

        let surface = Surface {
            hwnd,
            shadow,
            _target: target,
            root,
            plate_root,
            clip,
            edge,
            radius: Cell::new(radius),
            plate: Cell::new(plate),
            hidden: Cell::new(false),
            around: Cell::new(None),
            backdrop,
            tint,
            tint_brush,
        };
        surface.set_plate(px_, py, pw, ph, None)?;
        if visible {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(surface)
    }
}

/// Every motion slows down as it arrives, without a slow start: an animation started again while
/// one runs (the wave following the pointer) keeps moving instead of stalling at each restart.
fn ease_out(compositor: &Compositor) -> Result<CompositionEasingFunction> {
    Ok(compositor.CreateCubicBezierEasingFunction(Vector2 { X: 0.2, Y: 0.8 }, Vector2 { X: 0.3, Y: 1.0 })?.cast()?)
}

fn animate_scalar(compositor: &Compositor, object: &CompositionObject, property: &str, to: f32, ms: u64) -> Result<()> {
    let animation = compositor.CreateScalarKeyFrameAnimation()?;
    animation.InsertKeyFrameWithEasingFunction(1.0, to, &ease_out(compositor)?)?;
    animation.SetDuration(TimeSpan::from(Duration::from_millis(ms)))?;
    object.StartAnimation(&HSTRING::from(property), &animation)
}

fn animate_v2(compositor: &Compositor, object: &CompositionObject, property: &str, to: Vector2, ms: u64) -> Result<()> {
    let animation = compositor.CreateVector2KeyFrameAnimation()?;
    animation.InsertKeyFrameWithEasingFunction(1.0, to, &ease_out(compositor)?)?;
    animation.SetDuration(TimeSpan::from(Duration::from_millis(ms)))?;
    object.StartAnimation(&HSTRING::from(property), &animation)
}

fn animate_v3(compositor: &Compositor, object: &CompositionObject, property: &str, to: Vector3, ms: u64) -> Result<()> {
    let animation = compositor.CreateVector3KeyFrameAnimation()?;
    animation.InsertKeyFrameWithEasingFunction(1.0, to, &ease_out(compositor)?)?;
    animation.SetDuration(TimeSpan::from(Duration::from_millis(ms)))?;
    object.StartAnimation(&HSTRING::from(property), &animation)
}

/// How solid the bar is while it wears a maximized window's colour: enough to blend into the
/// window's own title bar.
const MATCH_OPACITY: f32 = 0.92;

/// The bar's tint: the maximized window's colour when it wears one, else the glass's own.
fn apply_bar_tint(app: &App, animate: bool) -> Result<()> {
    tint_bar(app, &app.surfaces[BAR], app.bar_match, animate)
}

/// A bar's tint: `matched`, the maximized window's colour, when it wears one, else the glass's own.
fn tint_bar(app: &App, bar: &Surface, matched: Option<Color>, animate: bool) -> Result<()> {
    let (colour, opacity) = match matched {
        Some(colour) => (colour, MATCH_OPACITY),
        None => (if app.dark { DARK_TINT } else { LIGHT_TINT }, glass(app, false).0),
    };
    bar.tint_brush.SetColor(colour)?;
    if animate {
        animate_scalar(&app.compositor, &bar.tint.cast()?, "Opacity", opacity, 220)
    } else {
        bar.tint.SetOpacity(opacity)
    }
}

/// Gives surface `s` the glass level, tint and frost in use (a bar added on another screen).
fn dress(app: &App, s: &Surface) -> Result<()> {
    let (tint_opacity, backdrop_opacity) = glass(app, false);
    s.tint_brush.SetColor(if app.dark { DARK_TINT } else { LIGHT_TINT })?;
    s.tint.SetOpacity(tint_opacity)?;
    s.backdrop.SetOpacity(backdrop_opacity)
}

/// The tint's opacity and the blurred backdrop's, for the dock (`dock`) or the bars, as the
/// options set them: the backdrop goes when the glass is opaque or does not blur.
pub(crate) fn glass(app: &App, dock: bool) -> (f32, f32) {
    let s = &app.settings;
    let (level, blur) = if dock { (s.dock_glass, s.dock_blur) } else { (s.bar_glass, s.bar_blur) };
    let level = (level as usize).min(LEVELS.len() - 1);
    let solid = level == LEVELS.len() - 1;
    (LEVELS[level].1, if solid || !blur { 0.0 } else { 1.0 })
}

/// Whether the glass's tint is dark for `tint` ("dark", "light" or "auto": as Windows shows
/// applications).
fn tint_is_dark(tint: &str) -> bool {
    match tint {
        "light" => false,
        "auto" => {
            let mut value = 1u32;
            let mut size = 4u32;
            let read = unsafe {
                windows::Win32::System::Registry::RegGetValueW(
                    windows::Win32::System::Registry::HKEY_CURRENT_USER,
                    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                    w!("AppsUseLightTheme"),
                    windows::Win32::System::Registry::RRF_RT_REG_DWORD,
                    None,
                    Some(&mut value as *mut u32 as *mut _),
                    Some(&mut size),
                )
            };
            !(read == windows::Win32::Foundation::ERROR_SUCCESS && value == 1)
        }
        _ => true,
    }
}

/// Changes the look's options, keeps them, and dresses every surface and the bar's text again.
pub(crate) fn change_look(change: impl FnOnce(&mut settings::Settings)) {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            change(&mut app.settings);
            settings::save(&app.settings);
            app.dark = tint_is_dark(&app.settings.tint);
        }
    });
    let _ = apply_look(true);
    // The text and icons follow the tint.
    refresh_bar(true);
}

/// Applies the glass level, tint and frost to every surface, and names them in the bar's title.
fn apply_look(animate: bool) -> Result<()> {
    APP.with(|app| {
        let app = app.borrow();
        let Some(app) = app.as_ref() else { return Ok(()) };
        app.dot_brush.SetColor(if app.dark { LIGHT_DOT } else { DARK_DOT })?;
        app.separator_brush.SetColor(if app.dark { LIGHT_SEPARATOR } else { DARK_SEPARATOR })?;
        let dock_hwnd = app.surfaces[DOCK].hwnd;
        for s in app.surfaces.iter().chain(std::iter::once(&app.tip.surface)).chain(app.extra_bars.iter().map(|b| &b.surface)) {
            // The dock's tooltip wears the dock's glass.
            let (tint_opacity, backdrop_opacity) = glass(app, s.hwnd == dock_hwnd || s.hwnd == app.tip.surface.hwnd);
            s.tint_brush.SetColor(if app.dark { DARK_TINT } else { LIGHT_TINT })?;
            if animate {
                animate_scalar(&app.compositor, &s.tint.cast()?, "Opacity", tint_opacity, 220)?;
                animate_scalar(&app.compositor, &s.backdrop.cast()?, "Opacity", backdrop_opacity, 220)?;
            } else {
                s.tint.SetOpacity(tint_opacity)?;
                s.backdrop.SetOpacity(backdrop_opacity)?;
            }
        }
        if app.bar_match.is_some() {
            apply_bar_tint(app, animate)?;
        }
        bars::retint(app, animate);
        Ok(())
    })
}

/// The keys of a focused surface: 1 to 5 the glass level, T a dark or light tint, Up and Down
/// the blur off or on (the Appearance page's options), H the dock's automatic hiding.
fn on_key(key: VIRTUAL_KEY) {
    match key {
        VK_1 | VK_2 | VK_3 | VK_4 | VK_5 => change_look(|s| {
            s.dock_glass = (key.0 - VK_1.0) as u8;
            s.bar_glass = s.dock_glass;
        }),
        VK_T => change_look(|s| s.tint = if s.tint == "light" { "dark".into() } else { "light".into() }),
        VK_UP => change_look(|s| (s.dock_blur, s.bar_blur) = (false, false)),
        VK_DOWN => change_look(|s| (s.dock_blur, s.bar_blur) = (true, true)),
        VK_H => APP.with(|app| {
            let mut app = app.borrow_mut();
            let Some(app) = app.as_mut() else { return };
            app.autohide = !app.autohide;
            app.pointer_seen = Instant::now();
            if !app.autohide && app.surfaces[DOCK].hidden.get() {
                let _ = show_dock(app);
            }
        }),
        _ => {}
    }
}

/// The dock's wave, worked out by the compositor at every frame rather than animated from here.
///
/// Property sets, each read by the next: `input` holds the pointer (set at each move) and how far
/// the wave is up (animated from 0 to 1 as the pointer enters, back as it leaves); `extras` holds
/// how much each icon grows (E0, E1…); `derived` holds the growth of the icons before each one
/// (S0, S1…, Sn the whole); `parts` and `shift` hold how far the row shifts so that the point
/// under the pointer stays under it (Shift). Every icon, dot, the separator, the plate and its shadow are
/// bound to those by expressions: a move of the pointer is one value set, and everything follows
/// in step, at the screen's own pace.
struct Wave {
    input: CompositionPropertySet,
    extras: CompositionPropertySet,
    derived: CompositionPropertySet,
    /// Each icon's share of the shift (P0, P1…), and the shift itself (Shift): the compositor
    /// refuses an expression past a certain length, so the sum is made in steps.
    parts: CompositionPropertySet,
    shift: CompositionPropertySet,
    /// The pointer as last set, and where the wave is going (0 at rest, 1 up).
    pointer: f32,
    target: f32,
}

impl Wave {
    fn new(compositor: &Compositor) -> Result<Self> {
        let input = compositor.CreatePropertySet()?;
        input.InsertScalar(&HSTRING::from("Pointer"), 0.0)?;
        input.InsertScalar(&HSTRING::from("Wave"), 0.0)?;
        Ok(Wave {
            input,
            extras: compositor.CreatePropertySet()?,
            derived: compositor.CreatePropertySet()?,
            parts: compositor.CreatePropertySet()?,
            shift: compositor.CreatePropertySet()?,
            pointer: 0.0,
            target: 0.0,
        })
    }

    /// An expression that can read the three sets, as `input`, `grow` and `row` (`e` is the constant).
    fn expression(&self, compositor: &Compositor, text: &str) -> Result<ExpressionAnimation> {
        let animation = compositor.CreateExpressionAnimationWithExpression(&HSTRING::from(text))?;
        animation.SetReferenceParameter(&HSTRING::from("input"), &self.input)?;
        animation.SetReferenceParameter(&HSTRING::from("grow"), &self.extras)?;
        animation.SetReferenceParameter(&HSTRING::from("row"), &self.derived)?;
        animation.SetReferenceParameter(&HSTRING::from("part"), &self.parts)?;
        animation.SetReferenceParameter(&HSTRING::from("place"), &self.shift)?;
        Ok(animation)
    }
}

/// How much icon `i` grows, from its rest centre `centre`, for a pointer at `pointer` and a wave
/// `wave` up: along half a cosine, over `WAVE_REACH` cells. The same sum as the compositor's.
fn growth(g: &DockGeometry, centre: f32, pointer: f32, wave: f32) -> f32 {
    let d = ((pointer - centre).abs() / (g.cell() * WAVE_REACH)).min(1.0);
    wave * g.icon * (g.peak - 1.0) * 0.5 * (1.0 + (PI * d).cos())
}

/// Binds the dock's icons, dots, separator, plate and shadow to the wave, for the icons now on it.
fn bind_wave(app: &App) -> Result<()> {
    let g = &app.geometry;
    let c = &app.compositor;
    let w = &app.wave;
    let n = app.icons.len();
    let f = |v: f32| format!("{v:.3}");
    let name = |prefix: &str, i: usize| HSTRING::from(format!("{prefix}{i}"));
    let (cell, reach, grow) = (g.cell(), g.cell() * WAVE_REACH, g.icon * (g.peak - 1.0));
    let rest_x = (g.win_w - g.rest_w) / 2.0;
    let plate_y = g.plate_y();
    let icon_bottom = plate_y + g.pad + g.icon;
    let dot_y = icon_bottom + (g.pad - g.dot) / 2.0;

    for i in 0..n {
        let text = format!("input.Wave * {} * 0.5 * (1 + Cos(Min(1, Abs(input.Pointer - {}) / {}) * 3.14159265))", f(grow), f(g.rest_centre(i)), f(reach));
        w.extras.InsertScalar(&name("E", i), 0.0)?;
        w.extras.StartAnimation(&name("E", i), &w.expression(c, &text)?)?;
    }
    let sum = |upto: usize| if upto == 0 { "0".to_string() } else { (0..upto).map(|j| format!("grow.E{j}")).collect::<Vec<_>>().join(" + ") };
    for i in 0..=n {
        w.derived.InsertScalar(&name("S", i), 0.0)?;
        w.derived.StartAnimation(&name("S", i), &w.expression(c, &sum(i))?)?;
    }
    // The shift: each icon's growth, counted for the part of its cell left of the pointer; kept so
    // the plate stays inside the window.
    for j in 0..n {
        let text = format!("grow.E{j} * Clamp((input.Pointer - {}) / {} + 0.5, 0, 1)", f(g.rest_centre(j)), f(cell));
        w.parts.InsertScalar(&name("P", j), 0.0)?;
        w.parts.StartAnimation(&name("P", j), &w.expression(c, &text)?)?;
    }
    let anchor = if n == 0 { "0".to_string() } else { (0..n).map(|j| format!("part.P{j}")).collect::<Vec<_>>().join(" + ") };
    let shift = format!("Min(Max({anchor}, row.S{n} - {}), {})", f(rest_x), f(rest_x));
    w.shift.InsertScalar(&HSTRING::from("Shift"), 0.0)?;
    w.shift.StartAnimation(&HSTRING::from("Shift"), &w.expression(c, &shift)?)?;

    let start = |object: &CompositionObject, property: &str, text: String| -> Result<()> {
        object.StartAnimation(&HSTRING::from(property), &w.expression(c, &text)?)
    };
    for (i, icon) in app.icons.iter().enumerate() {
        let size = format!("{} + grow.E{i}", f(g.icon));
        start(&icon.visual.cast()?, "Size", format!("Vector2({size}, {size})"))?;
        start(
            &icon.visual.cast()?,
            "Offset",
            format!("Vector3({} + row.S{i} - place.Shift, {} - grow.E{i}, 0)", f(g.rest_centre(i) - g.icon / 2.0), f(icon_bottom - g.icon)),
        )?;
        start(&icon.dot.cast()?, "Offset", format!("Vector3({} + row.S{i} + 0.5 * grow.E{i} - place.Shift, {}, 0)", f(g.rest_centre(i) - g.dot / 2.0), f(dot_y)))?;
        start(
            &icon.badge.cast()?,
            "Offset",
            format!("Vector3({} + row.S{i} + grow.E{i} - place.Shift, {} - grow.E{i}, 0)", f(g.rest_centre(i) + g.icon / 2.0), f(icon_bottom - g.icon)),
        )?;
    }

    // The separator: a thin line in the middle of the double gap, as tall as most of an icon at rest.
    if let Some(k) = g.separator_after.filter(|&k| k + 1 < n) {
        let width = app.scale.round().max(1.0);
        let height = g.icon * 0.7;
        let mid = (g.rest_centre(k) + g.rest_centre(k + 1)) / 2.0;
        app.separator.SetSize(Vector2 { X: width, Y: height })?;
        app.separator.SetOpacity(1.0)?;
        start(
            &app.separator.cast()?,
            "Offset",
            format!("Vector3({} + row.S{} - place.Shift, {}, 0)", f(mid - width / 2.0), k + 1, f(icon_bottom - g.icon / 2.0 - height / 2.0)),
        )?;
    } else {
        app.separator.SetOpacity(0.0)?;
    }

    // The desktop's bar: in the middle of the room after the last icon, following the plate's right end.
    if g.tail > 0.0 {
        let width = (2.0 * app.scale).round().max(2.0);
        let height = (g.icon * 0.5).round();
        app.desktop_bar.SetSize(Vector2 { X: width, Y: height })?;
        app.desktop_bar.SetOpacity(DESKTOP_BAR_REST)?;
        start(
            &app.desktop_bar.cast()?,
            "Offset",
            format!("Vector3({} + row.S{n} - place.Shift, {}, 0)", f(rest_x + g.rest_w - (g.pad + g.tail) / 2.0 - width / 2.0), f(icon_bottom - g.icon / 2.0 - height / 2.0)),
        )?;
    } else {
        app.desktop_bar.SetOpacity(0.0)?;
    }

    // The plate, its clip and edge, and its shadow.
    let dock = &app.surfaces[DOCK];
    let width = format!("{} + row.S{n}", f(g.rest_w));
    let size = format!("Vector2({width}, {})", f(g.plate_h));
    start(&dock.plate_root.cast()?, "Offset", format!("Vector3({} - place.Shift, {}, 0)", f(rest_x), f(plate_y)))?;
    start(&dock.plate_root.cast()?, "Size", size.clone())?;
    start(&dock.clip.cast()?, "Size", size.clone())?;
    start(&dock.edge.cast()?, "Size", format!("Vector2({width} - 1, {})", f(g.plate_h - 1.0)))?;
    let m = dock.shadow.margin as f32;
    dock.shadow.bind(
        &w.expression(c, &format!("Vector3({} - place.Shift, {}, 0)", f(m + rest_x), f(m + plate_y)))?,
        &w.expression(c, &size)?,
    )
}

/// Lays the dock out for a pointer at window x-coordinate `pointer` (`None`: at rest): the wave
/// rises over `ms` as the pointer enters, follows it at once, and settles over `ms` as it leaves
/// (0: at once).
///
/// Each icon's size follows the wave around the pointer; the icons sit side by side at their new
/// sizes, and the row is shifted so the point under the pointer stays under it, as a macOS dock
/// does. The compositor draws it (see `Wave`); this works out the same places for the tooltip,
/// the clicks and the window's region.
fn layout_dock(app: &mut App, pointer: Option<f32>, ms: u64) -> Result<()> {
    let target = if pointer.is_some() { 1.0 } else { 0.0 };
    if let Some(p) = pointer {
        app.wave.pointer = p;
        app.wave.input.InsertScalar(&HSTRING::from("Pointer"), p)?;
    }
    let input: CompositionObject = app.wave.input.cast()?;
    if ms == 0 {
        input.StopAnimation(&HSTRING::from("Wave"))?;
        app.wave.input.InsertScalar(&HSTRING::from("Wave"), target)?;
    } else if target != app.wave.target {
        animate_scalar(&app.compositor, &input, "Wave", target, ms)?;
    }
    app.wave.target = target;

    // The same sums, for where things end up.
    let g = &app.geometry;
    let n = app.icons.len();
    let p = app.wave.pointer;
    let extras: Vec<f32> = (0..n).map(|i| growth(g, g.rest_centre(i), p, target)).collect();
    let total: f32 = extras.iter().sum();
    let anchor: f32 = (0..n).map(|j| extras[j] * ((p - g.rest_centre(j)) / g.cell() + 0.5).clamp(0.0, 1.0)).sum();
    let rest_x = (g.win_w - g.rest_w) / 2.0;
    let shift = anchor.max(total - rest_x).min(rest_x);
    let icon_bottom = g.plate_y() + g.pad + g.icon;
    let mut before = 0.0;
    let places: Vec<(f32, f32)> = (0..n)
        .map(|i| {
            let place = (g.rest_centre(i) + before + extras[i] / 2.0 - shift, icon_bottom - g.icon - extras[i]);
            before += extras[i];
            place
        })
        .collect();
    let plate = (rest_x - shift, g.plate_y(), g.rest_w + total, g.plate_h);
    for (icon, (centre, top)) in app.icons.iter_mut().zip(places) {
        icon.centre = centre;
        icon.top = top;
    }
    app.surfaces[DOCK].plate.set(plate);
    Ok(())
}

/// Limits the dock window to its plate at rest; while the wave is up, to the plate's width over the
/// window's full height, where magnified icons rise. Outside it, clicks reach the windows below.
fn set_dock_region(app: &App, wave: bool) {
    let dock = &app.surfaces[DOCK];
    let (x, y, w, h) = dock.plate.get();
    // While the wave is up the plate moves and grows: the whole window takes the pointer, set once.
    let (left, top, right, bottom) = if wave {
        (0, 0, app.geometry.win_w.ceil() as i32, app.geometry.win_h.ceil() as i32)
    } else {
        (x.floor() as i32, y.floor() as i32, (x + w).ceil() as i32, (y + h).ceil() as i32)
    };
    unsafe {
        let region = CreateRectRgn(left, top, right, bottom);
        SetWindowRgn(dock.hwnd, Some(region), true); // the window now owns the region
    }
}

/// Brings the dock in line with the pinned and open applications: rebuilds it when the open
/// applications that are not pinned have changed (or when `force`, after a pin or unpin), and
/// shows the dot under every application that has an open window. `animate` fades and pops the
/// dots that change. While the pointer is on the dock, a rebuild waits for the next look.
fn sync_dock(mut force: bool, animate: bool) {
    let screen = APP.with(|app| {
        let app = app.try_borrow().ok()?;
        let app = app.as_ref()?;
        app.settings.dock_this_screen.then(|| unsafe { MonitorFromWindow(app.surfaces[DOCK].hwnd, MONITOR_DEFAULTTONEAREST) })
    });
    running::set_dock_screen(screen);
    let open = running::open_apps();
    let open_items = running::open_app_items();
    // An application quit from the dock's menu whose windows are gone: its icon goes now.
    let quit_done = QUITTING.with(|q| {
        let mut q = q.borrow_mut();
        let before = q.len();
        q.retain(|(key, at)| open.contains(key) && at.elapsed() < QUIT_WAIT);
        q.len() < before
    });
    if quit_done {
        force = true;
    }
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };

        // A pinned item saved as a path inside a Store application's install folder holds the
        // application's version, and breaks at its next update: once that application is open,
        // keep it by its AUMID instead.
        let mut migrated = false;
        for item in &mut app.pinned {
            if item.to_lowercase().contains(r"\windowsapps\")
                && let Some(aumid) = running::aumid_for_path(item)
            {
                *item = format!("{}{aumid}", running::APPS_FOLDER);
                migrated = true;
            }
        }
        if migrated {
            let _ = apps::save_pinned(&app.pinned);
            force = true;
        }

        let pinned_keys: HashSet<String> = app.pinned.iter().map(|p| running::item_key(p)).collect();
        // Those already shown stay in place while still open; newly opened ones come after them.
        let mut unpinned: Vec<String> = app
            .unpinned
            .iter()
            .filter(|p| {
                let key = running::item_key(p);
                open.contains(&key) && !pinned_keys.contains(&key)
            })
            .cloned()
            .collect();
        for (keys, item) in open_items {
            let key = running::item_key(&item);
            if !keys.iter().any(|k| pinned_keys.contains(k)) && !unpinned.iter().any(|p| running::item_key(p) == key) {
                unpinned.push(item);
            }
        }
        if (force || unpinned != app.unpinned) && (force || app.wave_since.is_none()) {
            app.unpinned = unpinned;
            if let Err(e) = rebuild_dock(app) {
                eprintln!("dock: {e}");
            }
            update_dots(app, &open, false);
        } else {
            update_dots(app, &open, animate);
        }
        update_badges(app);
    });
}

/// How far the dock stands above the screen's bottom edge, and the room kept above its plate, in
/// pixels at 100 %.
const DOCK_MARGIN: f32 = 18.0;
const DOCK_ANCHOR_GAP: f32 = 8.0;

/// Holds the strip along the bottom of the screen of `dock` for a dock of geometry `g`, and gives
/// where its window goes then; none when Windows refuses the strip.
fn anchored_place(dock: HWND, g: &DockGeometry, scale: f32) -> Option<(i32, i32)> {
    let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(MonitorFromWindow(dock, MONITOR_DEFAULTTONEAREST), &mut monitor) }.as_bool() {
        return None;
    }
    let margin = DOCK_MARGIN * scale;
    let height = dock_anchor::strip_height(g.plate_h, g.win_h - g.plate_y() - g.plate_h, margin, DOCK_ANCHOR_GAP * scale);
    let strip = dock_anchor::hold(monitor.rcMonitor, height)?;
    Some(dock_anchor::place(strip, g.win_w as i32, g.win_h as i32, margin.round() as i32))
}

/// Recreates the dock's icons for the pinned then the other open applications, resizes its window
/// around the same centre and bottom edge, and lays it out at rest.
fn rebuild_dock(app: &mut App) -> Result<()> {
    hide_tooltip(app);
    // The previews name their icon by its place, which the rebuild gives to another application.
    preview::hide(app);
    app.hovered = None;
    let children = app.surfaces[DOCK].root.Children()?;
    for icon in app.icons.drain(..) {
        children.Remove(&icon.visual)?;
        children.Remove(&icon.dot)?;
        children.Remove(&icon.badge)?;
    }

    // Every entry that has an icon; one without (a moved or deleted file) is left out. Drawn for
    // the largest dock and the largest growth, so a change of either reuses them.
    let largest = DockGeometry::new(app.scale, settings::DOCK_ICON_MAX, settings::DOCK_MAGNIFY_MAX, 1, None, false);
    let size = (largest.icon * largest.peak).round() as i32;
    let mut entries: Vec<(String, bool)> =
        app.pinned.iter().map(|p| (p.clone(), true)).chain(app.unpinned.iter().map(|p| (p.clone(), false))).collect();
    // The clock, when shown, at the dock's end.
    let clock_series = app.settings.dock_series.as_deref().filter(|_| app.settings.dock_clock_theme).map(std::path::Path::new);
    let clock_style = app.settings.dock_clock.then(|| clock::style(clock_series));
    if clock_style.is_some() {
        entries.push((clock::ITEM.to_string(), false));
    }
    let mut shown = Vec::new();
    for (path, pinned) in entries {
        let key = path.to_lowercase();
        if let Some(style) = clock_style.as_ref().filter(|_| path == clock::ITEM) {
            if !app.icon_cache.contains_key(&key) {
                // The series' dial, else Moorlet's.
                let digital = app.settings.dock_clock_digital;
                let face = style.face.as_ref().and_then(|file| dock_icons::pixels(file, size).ok()).unwrap_or_else(|| clock::drawn_face(size, !digital));
                match app.painter.surface_with(face, size) {
                    Ok(surface) => {
                        app.icon_cache.insert(key.clone(), surface);
                    }
                    Err(e) => {
                        eprintln!("clock: {e}");
                        continue;
                    }
                }
            }
            shown.push((path, pinned, clock::NAME.to_string(), app.icon_cache[&key].clone()));
            continue;
        }
        if !app.icon_cache.contains_key(&key) {
            let shown = app.name_cache.entry(key.clone()).or_insert_with(|| apps::display_name(&path)).clone();
            // The series' icon or the one chosen, else (none, or unreadable) the application's own.
            let chosen = dock_icons::picture(&app.settings, &path, &shown)
                .and_then(|file| dock_icons::pixels(&file, size).and_then(|p| app.painter.surface_with(p, size)).ok());
            match chosen.map(Ok).unwrap_or_else(|| app.painter.surface_for(&path, size)) {
                Ok(surface) => {
                    app.icon_cache.insert(key.clone(), surface);
                }
                Err(e) => {
                    eprintln!("no icon for {path}: {e}");
                    continue;
                }
            }
        }
        let name = app.name_cache.entry(key.clone()).or_insert_with(|| apps::display_name(&path)).clone();
        shown.push((path, pinned, name, app.icon_cache[&key].clone()));
    }

    let pinned_count = shown.iter().filter(|s| s.1).count();
    let separator_after = (pinned_count > 0 && pinned_count < shown.len()).then(|| pinned_count - 1);
    let desktop = app.settings.hide_taskbar && app.settings.dock_desktop;
    app.geometry = DockGeometry::new(app.scale, app.settings.dock_icon, app.settings.dock_magnify, shown.len(), separator_after, desktop);
    let g = &app.geometry;

    // The window keeps its centre and bottom edge, wherever the user dragged it, within the screen's
    // work area (a wider dock near an edge would otherwise run off it).
    let dock = &app.surfaces[DOCK];
    let mut rect = RECT::default();
    let mut work = RECT::default();
    unsafe {
        GetWindowRect(dock.hwnd, &mut rect)?;
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))?;
        let centre = (rect.left + rect.right) / 2;
        let left = (centre - g.win_w as i32 / 2).min(work.right - g.win_w as i32).max(work.left);
        // Anchored, it sits centred on the strip it holds along its screen's bottom edge.
        let anchored = (app.settings.dock_anchored && app.settings.dock_enabled).then(|| anchored_place(dock.hwnd, g, app.scale)).flatten();
        if anchored.is_none() {
            dock_anchor::release();
        }
        let (left, top) = anchored.unwrap_or((left, rect.bottom - g.win_h as i32));
        SetWindowPos(
            dock.hwnd,
            None,
            left,
            top,
            g.win_w as i32,
            g.win_h as i32,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )?;
    }

    let d = g.dot;
    app.clock = None;
    for (path, pinned, name, surface) in shown {
        let visual = app.compositor.CreateSpriteVisual()?;
        visual.SetBrush(&app.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
        children.InsertAtTop(&visual)?;
        // The clock's hands, or its figures, over its dial.
        if path == clock::ITEM
            && let Some(style) = &clock_style
        {
            let made = if app.settings.dock_clock_digital {
                clock::attach_digits(&app.compositor, &app.painter, &visual, style).map(clock::Clock::Digits)
            } else {
                clock::attach(&app.compositor, &visual, style).map(clock::Clock::Hands)
            };
            match made {
                Ok(face) => app.clock = Some(face),
                Err(e) => eprintln!("clock: {e}"),
            }
        }

        let circle = app.compositor.CreateEllipseGeometry()?;
        circle.SetCenter(Vector2 { X: d / 2.0, Y: d / 2.0 })?;
        circle.SetRadius(Vector2 { X: d / 2.0, Y: d / 2.0 })?;
        let circle_shape = app.compositor.CreateSpriteShapeWithGeometry(&circle)?;
        circle_shape.SetFillBrush(&app.dot_brush)?;
        let dot = app.compositor.CreateShapeVisual()?;
        dot.SetSize(Vector2 { X: d, Y: d })?;
        dot.SetCenterPoint(Vector3 { X: d / 2.0, Y: d / 2.0, Z: 0.0 })?;
        dot.SetOpacity(0.0)?;
        dot.Shapes()?.Append(&circle_shape)?;
        children.InsertAtTop(&dot)?;

        // Placed by its top-right quarter on the icon's top-right corner (see `bind_wave`).
        let badge = app.compositor.CreateSpriteVisual()?;
        badge.SetAnchorPoint(Vector2 { X: 0.75, Y: 0.25 })?;
        badge.SetOpacity(0.0)?;
        children.InsertAtTop(&badge)?;

        app.icons.push(DockIcon {
            key: running::item_key(&path),
            path,
            name,
            visual,
            dot,
            badge,
            badges: 0,
            running: false,
            pinned,
            centre: 0.0,
            top: 0.0,
            attention: None,
        });
    }

    app.surfaces[DOCK].around.set(Some(((g.win_w - g.rest_w) / 2.0, g.plate_y(), g.rest_w, g.plate_h)));
    bind_wave(app)?;
    layout_dock(app, None, 0)?;
    set_dock_region(app, false);
    app.surfaces[DOCK].sync_shadow()
}

/// Shows on each dock icon how many notifications the centre keeps for its application, or
/// nothing when it keeps none or the user turned the counts off.
fn update_badges(app: &mut App) {
    // The counts stay quiet during a focus session.
    let on = app.settings.dock_badges && !timer::focused();
    let height = (app.geometry.icon * 0.4).max((16.0 * app.scale).round()).round();
    let compositor = app.compositor.clone();
    for icon in &mut app.icons {
        let count = if on { notifications::pending_for(&icon.key) } else { 0 };
        if count == icon.badges {
            continue;
        }
        let shown = icon.badges > 0;
        icon.badges = count;
        if count > 0 {
            let Ok(label) = app.painter.badge(count, height) else { continue };
            let Ok(brush) = compositor.CreateSurfaceBrushWithSurface(&label.surface) else { continue };
            let _ = icon.badge.SetBrush(&brush);
            let _ = icon.badge.SetSize(Vector2 { X: label.width, Y: label.height });
        }
        if let Ok(badge) = icon.badge.cast::<CompositionObject>() {
            if shown != (count > 0) {
                let _ = animate_scalar(&compositor, &badge, "Opacity", if count > 0 { 1.0 } else { 0.0 }, 200);
            }
        }
    }
}

/// Shows the dot under every dock application in `open`, and hides the others.
fn update_dots(app: &mut App, open: &HashSet<String>, animate: bool) {
    let compositor = app.compositor.clone();
    for icon in &mut app.icons {
        let running = open.contains(&icon.key);
        if running == icon.running {
            continue;
        }
        icon.running = running;
        let to = if running { 1.0 } else { 0.0 };
        let Ok(dot) = icon.dot.cast::<CompositionObject>() else { continue };
        if !animate {
            let _ = icon.dot.SetOpacity(to);
            continue;
        }
        let _ = animate_scalar(&compositor, &dot, "Opacity", to, 260);
        if running {
            // A small pop as the application appears.
            if let Ok(pop) = compositor.CreateVector3KeyFrameAnimation() {
                let _ = pop.InsertKeyFrame(0.0, Vector3 { X: 0.2, Y: 0.2, Z: 1.0 });
                let _ = pop.InsertKeyFrame(0.6, Vector3 { X: 1.4, Y: 1.4, Z: 1.0 });
                let _ = pop.InsertKeyFrame(1.0, Vector3 { X: 1.0, Y: 1.0, Z: 1.0 });
                let _ = pop.SetDuration(TimeSpan::from(Duration::from_millis(320)));
                let _ = dot.StartAnimation(&HSTRING::from("Scale"), &pop);
            }
        }
    }
}

/// The first window command: this plus the window's index brings that window to the front.
const CMD_WINDOW: usize = 900;

/// The title of a window, for listing an application's windows.
fn window_title(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    let n = unsafe { GetWindowTextW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..n.max(0) as usize])
}

/// An application's open windows as panel lines: each brings its window to the front.
fn window_rows(key: &str) -> Vec<panel::Row> {
    let windows = running::windows_of(key);
    if windows.len() < 2 {
        return Vec::new();
    }
    let mut rows = vec![panel::Row::Section("Fenêtres".to_string())];
    rows.extend(windows.iter().take(8).enumerate().map(|(i, w)| {
        let title = window_title(*w);
        panel::Row::Command {
            id: CMD_WINDOW + i,
            glyph: Some('\u{E737}'),
            text: if title.is_empty() { "Sans titre".to_string() } else { title },
            detail: None,
        }
    }));
    rows.push(panel::Row::Separator);
    rows
}

/// Brings the application's window picked in `window_rows` to the front.
fn pick_window(key: &str, command: usize) {
    if let Some(window) = command.checked_sub(CMD_WINDOW).and_then(|i| running::windows_of(key).get(i).copied()) {
        running::bring_to_front(window);
    }
}

/// The right-click panel of a dock icon: its windows, open or show the application, a new window,
/// keep it in or remove it from the dock, show its file in File Explorer, quit it.
/// The tooltip names the desktop's bar rather than an icon.
static DESKTOP_TIP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// An icon's menu is open over the dock: the tooltip stays hidden meanwhile.
static DOCK_MENU_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A right click on the dock off its icons: the logo menu (Moorlet's options among it), above
/// the dock at `x`; with the bar turned off it is the way to them.
fn logo_menu_from_dock(dock: HWND, x: f32) {
    let found = APP.with(|app| {
        let app = app.try_borrow().ok()?;
        let app = app.as_ref()?;
        hide_tooltip(app);
        let (_, top, _, _) = app.surfaces[DOCK].plate_on_screen()?;
        let mut rect = RECT::default();
        unsafe { GetWindowRect(dock, &mut rect).ok()? };
        Some((POINT { x: rect.left + x.round() as i32, y: top - (8.0 * app.scale).round() as i32 }, app.surfaces[BAR].hwnd))
    });
    let Some((above, bar)) = found else { return };
    PANEL_ABOVE.set(Some(above));
    logo_menu(bar);
    PANEL_ABOVE.set(None);
}

fn on_context_menu(hwnd: HWND, lparam: LPARAM) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let picked = APP.with(|app| {
        let app = app.try_borrow().ok()?;
        let app = app.as_ref()?;
        let icon = &app.icons[icon_at(app, x)?];
        let mut dock = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut dock).ok()? };
        let at = POINT { x: dock.left + icon.centre.round() as i32, y: dock.top + icon.top.round() as i32 - (8.0 * app.scale).round() as i32 };
        Some((icon.path.clone(), icon.key.clone(), icon.name.clone(), icon.pinned, at))
    });
    let Some((path, key, name, pinned, at)) = picked.filter(|p| p.0 != clock::ITEM) else {
        logo_menu_from_dock(hwnd, x);
        return;
    };
    let packaged = running::aumid_of(&path).is_some();
    // File Explorer's icon and a pinned folder's offer to keep another folder.
    let offers_folder = running::exe_name(&path) == "explorer.exe" || stack::is_folder(&path);
    // Read once: the menu is built again every second.
    let recent_files = recent::files_for(&key, RECENT_SHOWN);
    // Whether the user chose this icon, and whether the series gives it one of its own.
    let (icon_chosen, series_icon, series) = APP.with(|app| {
        let app = app.try_borrow().ok();
        let Some(app) = app.as_ref().and_then(|a| a.as_ref()) else { return (false, false, None) };
        let chosen = app.settings.dock_icon_choices.contains_key(&path.to_lowercase());
        (chosen, dock_icons::picture(&app.settings, &path, &name).is_some(), app.settings.dock_series.clone())
    });
    APP.with(|app| {
        if let Ok(app) = app.try_borrow()
            && let Some(app) = app.as_ref()
        {
            hide_tooltip(app);
        }
    });

    let mut build = |_: usize| -> panel::Page {
        let running = !running::windows_of(&key).is_empty();
        let command = |id: usize, glyph: char, text: &str| panel::Row::Command { id, glyph: Some(glyph), text: text.to_string(), detail: None };
        let mut rows = vec![panel::Row::Section(name.clone())];
        rows.extend(window_rows(&key));
        if running {
            rows.push(command(CMD_SHOW, '\u{E8A7}', "Afficher"));
            rows.push(command(CMD_NEW_WINDOW, '\u{E710}', "Nouvelle fenêtre"));
        } else {
            rows.push(command(CMD_OPEN, '\u{E8A7}', "Ouvrir"));
        }
        rows.push(if pinned { command(CMD_UNPIN, '\u{E77A}', "Retirer du dock") } else { command(CMD_PIN, '\u{E718}', "Garder dans le dock") });
        if offers_folder {
            rows.push(command(CMD_ADD_FOLDER, '\u{E8F4}', "Garder un dossier dans le dock…"));
        }
        // A packaged application's files are in a protected folder File Explorer does not open.
        if !packaged {
            rows.push(command(CMD_REVEAL, '\u{E838}', "Afficher dans l’Explorateur"));
        }
        rows.push(command(CMD_ICON, '\u{E790}', "Changer l’icône…"));
        if icon_chosen {
            rows.push(command(CMD_ICON_RESET, '\u{E72C}', if series.is_some() { "Icône de la série" } else { "Icône d’origine" }));
        } else if series_icon {
            rows.push(command(CMD_ICON_OWN, '\u{E8B9}', "Garder l’icône de l’application"));
        }
        if !recent_files.is_empty() {
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Section("Récents".to_string()));
            for (i, file) in recent_files.iter().enumerate() {
                let text = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let folder = file.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string());
                rows.push(panel::Row::Command { id: CMD_RECENT + i, glyph: Some('\u{E8A5}'), text, detail: folder });
            }
        }
        if running {
            rows.push(panel::Row::Separator);
            rows.push(command(CMD_QUIT, '\u{E711}', "Quitter"));
        }
        panel::Page { title: None, rows }
    };
    DOCK_MENU_OPEN.store(true, std::sync::atomic::Ordering::Relaxed);
    let command = panel::show(hwnd, panel::Anchor::Above(at), &mut build, &mut |_| {});
    DOCK_MENU_OPEN.store(false, std::sync::atomic::Ordering::Relaxed);

    match command {
        CMD_OPEN | CMD_NEW_WINDOW => launch(&path),
        CMD_SHOW => {
            if let Some(&front) = running::windows_of(&key).first() {
                running::bring_to_front(front);
            }
        }
        CMD_PIN | CMD_UNPIN => {
            APP.with(|app| {
                let Ok(mut app) = app.try_borrow_mut() else { return };
                let Some(app) = app.as_mut() else { return };
                if command == CMD_PIN {
                    if !app.pinned.iter().any(|p| p.eq_ignore_ascii_case(&path)) {
                        app.pinned.push(path.clone());
                    }
                } else {
                    app.pinned.retain(|p| !p.eq_ignore_ascii_case(&path));
                }
                // A failure only means the change is not kept for the next run.
                let _ = apps::save_pinned(&app.pinned);
            });
            sync_dock(true, false);
        }
        CMD_ADD_FOLDER => {
            if let Some(folder) = ai_settings::pick_folder(hwnd, None, "Dossier à garder dans le dock") {
                pin(vec![folder.to_string_lossy().into_owned()]);
            }
        }
        CMD_REVEAL => unsafe {
            let args = HSTRING::from(format!("/select,\"{path}\""));
            ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, PCWSTR::null(), SW_SHOWNORMAL);
        },
        CMD_ICON => {
            let start = series.as_deref().map(std::path::PathBuf::from).unwrap_or_else(dock_icons::root);
            if let Some(file) = dock_icons::pick_picture(hwnd, Some(&start)) {
                change_settings(|s| {
                    let choice = dock_icons::choice_for(s, &file);
                    s.dock_icon_choices.insert(path.to_lowercase(), choice);
                });
                refresh_dock_icons();
            }
        }
        CMD_ICON_OWN | CMD_ICON_RESET => {
            change_settings(|s| {
                if command == CMD_ICON_OWN {
                    s.dock_icon_choices.insert(path.to_lowercase(), String::new());
                } else {
                    s.dock_icon_choices.remove(&path.to_lowercase());
                }
            });
            refresh_dock_icons();
        }
        CMD_QUIT => {
            for window in running::windows_of(&key) {
                unsafe {
                    let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            // Its icon leaves the dock as soon as its windows are gone, pointer on the dock or not.
            QUITTING.with(|q| q.borrow_mut().push((key.clone(), Instant::now())));
        }
        id if (CMD_RECENT..CMD_RECENT + RECENT_SHOWN).contains(&id) => {
            if let Some(file) = recent_files.get(id - CMD_RECENT) {
                launch(&file.to_string_lossy());
            }
        }
        id if id >= CMD_WINDOW => pick_window(&key, id),
        _ => {}
    }
}

fn launch(path: &str) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
}

/// Files were dropped on the dock: opens them with the icon they landed on, or pins the programs
/// among them when they landed beside the icons.
fn on_drop(handle: HDROP) {
    // The drop is read and released first: nothing below needs it, and the state is borrowed after.
    let files: Vec<String> = drop::files(handle).iter().map(|f| drop::resolve(f)).collect();
    let at = drop::point(handle);
    unsafe { DragFinish(handle) };

    let action = APP.with(|app| {
        let Ok(app) = app.try_borrow() else { return drop::Drop::Nothing };
        let Some(app) = app.as_ref() else { return drop::Drop::Nothing };
        // A drop in the strip above the plate counts as beside the icons.
        let (_, plate_y, _, plate_h) = app.surfaces[DOCK].plate.get();
        let on_plate = (at.y as f32) >= plate_y && (at.y as f32) < plate_y + plate_h;
        let target = if on_plate { icon_at(app, at.x as f32).map(|i| app.icons[i].path.clone()) } else { None };
        drop::decide(target.as_deref(), &files)
    });

    match action {
        drop::Drop::OpenWith { app, files } => unsafe {
            let parameters = HSTRING::from(drop::quoted(&files));
            ShellExecuteW(None, w!("open"), &HSTRING::from(app), &parameters, PCWSTR::null(), SW_SHOWNORMAL);
        },
        drop::Drop::Pin(items) => pin(items),
        drop::Drop::Nothing => {}
    }
}

/// Adds these programs or folders to the dock, those not pinned yet, and keeps the list.
fn pin(items: Vec<String>) {
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        for item in items {
            if !app.pinned.iter().any(|p| p.eq_ignore_ascii_case(&item)) {
                app.pinned.push(item);
            }
        }
        // A failure only means the change is not kept for the next run.
        let _ = apps::save_pinned(&app.pinned);
    });
    sync_dock(true, false);
}

/// The dock icon whose cell at rest holds window x-coordinate `x`. While the wave is up the row is
/// anchored at the pointer, so this is also the icon under the pointer.
/// The desktop's bar's opacity at rest and under the pointer.
const DESKTOP_BAR_REST: f32 = 0.55;
const DESKTOP_BAR_HOVER: f32 = 1.0;

/// Whether window x-coordinate `x` is on the room at the plate's right end that shows the desktop.
fn on_desktop_bar(app: &App, x: f32) -> bool {
    let g = &app.geometry;
    let (left, _, width, _) = app.surfaces[DOCK].plate.get();
    g.tail > 0.0 && x >= left + width - g.tail - g.pad / 2.0 && x <= left + width
}

fn icon_at(app: &App, x: f32) -> Option<usize> {
    let g = &app.geometry;
    (0..app.icons.len()).find(|&i| (x - g.rest_centre(i)).abs() < g.cell() / 2.0)
}

/// Draws the tooltip's label for dock icon `i` and sizes the tooltip to it.
fn render_tooltip(app: &mut App, i: usize) -> Result<()> {
    let name = app.icons[i].name.clone();
    render_tooltip_text(app, &name)
}

/// Draws `text` as the tooltip's label and sizes the tooltip to it.
fn render_tooltip_text(app: &mut App, text: &str) -> Result<()> {
    let px = |v: f32| (v * app.scale).round();
    let ink = if app.dark { LIGHT_INK } else { DARK_INK };
    let label = app.painter.label(text, px(13.0), ink)?;
    let (pad_x, pad_y) = (px(12.0), px(6.0));
    app.tip.size = ((label.width + 2.0 * pad_x) as i32, (label.height + 2.0 * pad_y) as i32);
    app.tip.label.SetBrush(&app.compositor.CreateSurfaceBrushWithSurface(&label.surface)?)?;
    app.tip.label.SetSize(Vector2 { X: label.width, Y: label.height })?;
    app.tip.label.SetOffset(Vector3 { X: pad_x, Y: pad_y, Z: 0.0 })?;
    Ok(())
}

/// Puts the tooltip above dock icon `i` where it now is; `fade` plays its entrance.
fn place_tooltip(app: &App, i: usize, fade: bool) -> Result<()> {
    let icon = &app.icons[i];
    place_tooltip_at(app, icon.centre, icon.top, fade)
}

/// Puts the tooltip above what is centred on window x-coordinate `centre` with its top at `top`.
fn place_tooltip_at(app: &App, centre: f32, top: f32, fade: bool) -> Result<()> {
    let mut dock = RECT::default();
    unsafe { GetWindowRect(app.surfaces[DOCK].hwnd, &mut dock)? };
    let (w, h) = app.tip.size;
    let x = dock.left + centre.round() as i32 - w / 2;
    let y = dock.top + top.round() as i32 - h - (8.0 * app.scale).round() as i32;
    app.tip.surface.place_window(x, y, w, h, h as f32 / 2.0, true)?;
    if fade {
        let root: CompositionObject = app.tip.surface.root.cast()?;
        app.tip.surface.root.SetOpacity(0.0)?;
        animate_scalar(&app.compositor, &root, "Opacity", 1.0, 120)?;
    }
    Ok(())
}

/// Reads the bar's status again and redraws it if it changed (always when `force`).
fn refresh_bar(force: bool) {
    let mut status = bar::read_status();
    // A bar of its own on each screen names the application in front on its screen.
    let own_screen = APP.with(|app| {
        let app = app.try_borrow().ok()?;
        let app = app.as_ref()?;
        (bars::Mode::of(&app.settings.bar_screens) == bars::Mode::Each).then(|| bars::main_screen(&app.settings).monitor)
    });
    let front = match own_screen {
        Some(monitor) => running::front_window_on(monitor).and_then(running::app_of),
        None => running::app_of(running::foreground()),
    };
    // The notification-area applications change rarely, and listing them reads every process:
    // every five seconds is enough.
    let read_tray = force || APP.with(|a| a.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.bar_ticks % 5 == 0)).unwrap_or(true));
    let tray_apps = read_tray.then(|| {
        let own = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
        tray::running_tray_apps(&HashSet::from([own]))
    });
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        app.bar_ticks = app.bar_ticks.wrapping_add(1);
        // The application in front, named as on the dock; the desktop when none.
        status.app = match &front {
            Some((_, item)) => app.name_cache.entry(item.to_lowercase()).or_insert_with(|| apps::display_name(item)).clone(),
            None => "Bureau".to_string(),
        };
        app.front_app = front;
        if let Some(list) = tray_apps
            && list != app.tray_apps
            && let Err(e) = set_tray_apps(app, list)
        {
            eprintln!("tray: {e}");
        }
        // Each application on the bar unless the user keeps it under the chevron.
        let under = &app.settings.tray_in_chevron;
        status.tray = (0..app.tray_apps.len()).filter(|&i| !under.contains(&app.tray_apps[i].path.to_lowercase())).collect();
        status.tray_more = status.tray.len() < app.tray_apps.len();
        app.bar_raw = status.clone();
        status.hide(&app.settings.bar_hidden);
        status.apply_thresholds(&app.settings.bar_thresholds);
        alerts::check(app);
        alerts::check_user(&app.settings.alerts);
        end_quiet(app);
        timer::check();
        // A maximized window in front lends the bar its colour; the text follows it.
        let matched = sampler::maximized_colour(app.surfaces[BAR].hwnd);
        let recolour = matched != app.bar_match;
        if recolour {
            app.bar_match = matched;
            let _ = apply_bar_tint(app, true);
        }
        if force || recolour || status != app.bar_status {
            app.bar_status = status;
            repaint_bar(app);
        }
        bars::refresh(app, force);
    });
}

/// The visualizer's beat: starts reading the sound when music plays, and redraws the main bar
/// with the new bars while it reads (only its music item changes).
fn on_visualizer_tick() {
    if !visualizer::enabled() {
        return;
    }
    if !visualizer::running() {
        if media::current().is_some_and(|m| m.playing) {
            visualizer::start();
        }
        return;
    }
    let bars = visualizer::spectrum();
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        if app.bar_status.set_spectrum(bars.clone()) {
            repaint_bar(app);
        }
    });
}

fn repaint_bar(app: &mut App) {
    // The window's size: the plate is narrower while the bar is folded to its logo.
    let (w, h) = bars::window_size(&app.surfaces[BAR]);
    let dark_text = match app.bar_match {
        Some(colour) => sampler::wants_dark_text(colour),
        None => !app.dark,
    };
    let ink = if dark_text { DARK_INK } else { LIGHT_INK };
    match bar::paint(&app.painter, &app.bar_surface, w, h, app.scale, &app.bar_status, ink, app.bar_hover, &app.settings.bar_order, &app.settings.bar_gaps) {
        Ok(cells) => app.bar_cells = cells,
        Err(e) => eprintln!("bar: {e}"),
    }
    // Each notification-area icon sits centred in its cell; one without a cell (no room) is hidden.
    let size = (18.0 * app.scale).round();
    for (i, visual) in app.tray_visuals.iter().enumerate() {
        match app.bar_cells.iter().find(|c| c.item == bar::Item::Tray(i)) {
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
}

/// Replaces the bar's notification-area applications and their icon visuals.
fn set_tray_apps(app: &mut App, list: Vec<tray::TrayApp>) -> Result<()> {
    let children = app.surfaces[BAR].root.Children()?;
    for visual in app.tray_visuals.drain(..) {
        children.Remove(&visual)?;
    }
    let tray = DockGeometry::new(app.scale, 48, settings::DOCK_MAGNIFY_DEFAULT, 1, None, false);
    let size = (tray.icon * tray.peak).round() as i32;
    for entry in &list {
        // The icon as the notification area shows it when Windows kept its picture, else the
        // executable's own.
        let key = match &entry.snapshot {
            Some(_) => format!("tray:{}|{}", entry.path.to_lowercase(), entry.name),
            None => entry.path.to_lowercase(),
        };
        if !app.icon_cache.contains_key(&key) {
            let picture = entry.snapshot.as_deref().and_then(|png| icons::png_pixels(png, size).ok());
            let surface = match picture {
                Some(pixels) => app.painter.surface_with(pixels, size)?,
                None => app.painter.surface_for(&entry.path, size)?,
            };
            app.icon_cache.insert(key.clone(), surface);
        }
        let visual = app.compositor.CreateSpriteVisual()?;
        visual.SetBrush(&app.compositor.CreateSurfaceBrushWithSurface(&app.icon_cache[&key])?)?;
        children.InsertAtTop(&visual)?;
        app.tray_visuals.push(visual);
    }
    app.tray_apps = list;
    bars::set_tray(app)
}

/// The item under x-coordinate `x` of bar `hwnd` (the main bar or another screen's).
fn bar_item_at(app: &App, hwnd: HWND, x: f32) -> Option<bar::Item> {
    cells_of(app, hwnd).iter().find(|c| x >= c.left && x < c.right).map(|c| c.item)
}

/// The cells of bar `hwnd`.
fn cells_of(app: &App, hwnd: HWND) -> &[bar::Cell] {
    match bars::find(app, hwnd) {
        Some(i) => &app.extra_bars[i].cells,
        None => &app.bar_cells,
    }
}

/// What bar `hwnd` shows.
fn status_of(app: &App, hwnd: HWND) -> &bar::Status {
    match bars::find(app, hwnd) {
        Some(i) => &app.extra_bars[i].status,
        None => &app.bar_status,
    }
}

thread_local! {
    /// While the floating bar is being stretched: its centre on the screen, which stays put.
    static BAR_STRETCH: Cell<Option<i32>> = const { Cell::new(None) };
}

/// Whether the pointer is on one end of the floating bar, where dragging stretches it.
fn on_bar_end(hwnd: HWND) -> bool {
    let floating = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| (!a.settings.bar_full_width, a.scale))));
    let Some((true, scale)) = floating else { return false };
    let (mut at, mut rect) = (POINT::default(), RECT::default());
    unsafe {
        if GetCursorPos(&mut at).is_err() || GetWindowRect(hwnd, &mut rect).is_err() {
            return false;
        }
    }
    let edge = (BAR_EDGE * scale).round() as i32;
    at.y >= rect.top && at.y < rect.bottom && (at.x - rect.left < edge || rect.right - at.x <= edge)
}

/// Starts stretching the floating bar: both ends move, so it stays centred where it is.
fn start_bar_stretch(hwnd: HWND) {
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
        BAR_STRETCH.set(Some((rect.left + rect.right) / 2));
        unsafe { SetCapture(hwnd) };
    }
}

/// The floating bar follows the pointer: twice its distance to the centre wide.
fn stretch_bar() {
    let Some(centre) = BAR_STRETCH.get() else { return };
    let mut at = POINT::default();
    if unsafe { GetCursorPos(&mut at) }.is_err() {
        return;
    }
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        let work = bars::main_screen(&app.settings).work;
        let (x, y, w, h, radius) = floating_bar(app.scale, work, Some(centre), 2 * (at.x - centre).abs());
        if let Err(e) = size_bar(app, x, y, w, h, radius) {
            eprintln!("bar: {e}");
        }
    });
}

/// Ends the stretch and keeps the width for the next start.
fn end_bar_stretch(hwnd: HWND) {
    if BAR_STRETCH.take().is_none() {
        return;
    }
    unsafe {
        let _ = ReleaseCapture();
    }
    let mut rect = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        app.settings.bar_width = Some(((rect.right - rect.left) as f32 / app.scale).round() as u32);
        settings::save(&app.settings);
        // The other screens' bars take the new width.
        if let Err(e) = bars::arrange(app) {
            eprintln!("bar: {e}");
        }
    });
}

/// A press on an item of the bar's right: held for `HOLD_MS`, it picks the item's group up, to
/// move it among the others; released sooner, it is a click.
#[derive(Clone, Copy)]
struct BarHold {
    /// The bar it happens on.
    bar: HWND,
    item: bar::Item,
    group: &'static str,
    /// How far right of its group's left edge the press was: the group follows the pointer so.
    grab: f32,
    /// On an AI cell: its place among them, to move that service among the others.
    tool: Option<usize>,
    moving: bool,
}

/// The AI cell at `x` on the bar: its place among the AI cells.
fn ai_cell_at(app: &App, x: f32) -> Option<usize> {
    app.bar_cells.iter().filter(|c| c.item == bar::Item::Ai).position(|c| x >= c.left && x < c.right)
}

/// How long a press is held before it picks the item up.
const HOLD_MS: u32 = 400;

thread_local! {
    static BAR_HOLD: Cell<Option<BarHold>> = const { Cell::new(None) };
}

/// A press on the bar: on an item of its right, the start of a possible hold.
fn press_bar(hwnd: HWND, lparam: LPARAM) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    // The AI services move among themselves on the main bar only.
    let found = APP.with(|app| {
        app.try_borrow().ok().and_then(|a| {
            a.as_ref().and_then(|a| {
                let item = bar_item_at(a, hwnd, x)?;
                let left = cells_of(a, hwnd).iter().filter(|c| bar::group(c.item).is_some() && bar::group(c.item) == bar::group(item)).map(|c| c.left).fold(f32::MAX, f32::min);
                Some((item, ai_cell_at(a, x).filter(|_| bars::find(a, hwnd).is_none()), x - left))
            })
        })
    });
    if let Some((item, tool, grab)) = found
        && let Some(group) = bar::group(item)
    {
        BAR_HOLD.set(Some(BarHold { bar: hwnd, item, group, grab, tool, moving: false }));
        unsafe {
            SetCapture(hwnd);
            SetTimer(Some(hwnd), HOLD_TIMER, HOLD_MS, None);
        }
    }
}

/// The press was held: its item is picked up, highlighted, under a move cursor.
fn pick_up_bar_item(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), HOLD_TIMER);
    }
    let Some(mut hold) = BAR_HOLD.get() else { return };
    hold.moving = true;
    BAR_HOLD.set(Some(hold));
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            set_bar_hover(app, hold.bar, Some(hold.item));
        }
    });
    if let Ok(cursor) = unsafe { LoadCursorW(None, IDC_SIZEALL) } {
        unsafe { SetCursor(Some(cursor)) };
    }
}

/// The picked-up group follows the pointer: past the middle of a neighbouring group, it takes
/// that group's place.
fn move_bar_item(lparam: LPARAM) {
    let Some(hold) = BAR_HOLD.get().filter(|h| h.moving) else { return };
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    // An AI cell moves among the AI cells while the pointer stays over them.
    if let Some(moved) = move_ai_cell(hold, x) {
        if moved {
            refresh_bar(false);
        }
        return;
    }
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        // The groups shown, in their order on the bar, and where each spans.
        let mut groups: Vec<(&'static str, f32, f32)> = Vec::new();
        for cell in cells_of(app, hold.bar) {
            let Some(g) = bar::group(cell.item) else { continue };
            match groups.iter_mut().find(|s| s.0 == g) {
                Some(span) => span.2 = span.2.max(cell.right),
                None => groups.push((g, cell.left, cell.right)),
            }
        }
        let Some(from) = groups.iter().position(|s| s.0 == hold.group) else { return };
        // The group follows the pointer: first the spaces on its two sides change (it opens one
        // where it leaves and closes the other); once it touches its neighbour, past the
        // neighbour's middle the two swap places.
        let screen = screen_of(app, hold.bar);
        let scale = app.scale;
        let delta = (x - hold.grab) - groups[from].1;
        // Where the left side (the logo and the application's name) ends.
        let left_end = cells_of(app, hold.bar).iter().filter(|c| matches!(c.item, bar::Item::Logo | bar::Item::App)).map(|c| c.right).fold(0.0, f32::max);
        let after = groups.get(from + 1).map_or("_end", |s| s.0);
        let gaps = gaps_mut(&mut app.settings, screen.as_deref());
        let gap = |gaps: &std::collections::BTreeMap<String, f32>, k: &str| gaps.get(k).copied().unwrap_or(0.0) * scale;
        let (shrink, grow) = if delta < 0.0 { (hold.group, after) } else { (after, hold.group) };
        let mut taken = delta.abs().min(gap(gaps, shrink));
        // The first group has the free middle of the bar on its left, up to the logo and the
        // application's name: it moves into it.
        if delta < 0.0 && from == 0 && taken < 1.0 {
            let free = groups[0].1 - left_end - 8.0 * scale;
            taken = delta.abs().min(free.max(0.0));
            if taken >= 1.0 {
                gaps.insert(after.to_string(), (gap(gaps, after) + taken) / scale);
                repaint_any_bar(app, hold.bar);
                return;
            }
        }
        if taken >= 1.0 {
            let rest = gap(gaps, shrink) - taken;
            let more = gap(gaps, grow) + taken;
            for (k, v) in [(shrink, rest), (grow, more)] {
                if v < 0.5 {
                    gaps.remove(k);
                } else {
                    gaps.insert(k.to_string(), v / scale);
                }
            }
            repaint_any_bar(app, hold.bar);
            return;
        }
        // Against its neighbour: past that neighbour's middle, they swap.
        let to = if delta < 0.0 { from.checked_sub(1) } else { Some(from + 1).filter(|&t| t < groups.len()) };
        let Some(to) = to else { return };
        let middle = (groups[to].1 + groups[to].2) / 2.0;
        if (to > from && x < middle) || (to < from && x > middle) {
            return;
        }
        let moved = groups.remove(from);
        groups.insert(to, moved);
        // The groups shown take their new order; those not shown keep their places.
        let shown: Vec<&str> = groups.iter().map(|s| s.0).collect();
        let mut next = shown.iter();
        let order = bar::effective_order(&parts_of(&app.settings, screen.as_deref()).1)
            .into_iter()
            .map(|k| if shown.contains(&k.as_str()) { next.next().map_or(k, |s| s.to_string()) } else { k })
            .collect();
        *parts_mut(&mut app.settings, screen.as_deref()).1 = order;
        repaint_any_bar(app, hold.bar);
    });
}

/// A held AI cell over the AI cells: past the middle of another, the two services swap places
/// (the services not shown keep theirs). `None` when the pointer is off the AI cells, where the
/// whole group moves; otherwise whether the order changed.
fn move_ai_cell(mut hold: BarHold, x: f32) -> Option<bool> {
    let k = hold.tool?;
    APP.with(|app| {
        let mut app = app.try_borrow_mut().ok()?;
        let app = app.as_mut()?;
        let spans: Vec<(f32, f32)> = app.bar_cells.iter().filter(|c| c.item == bar::Item::Ai).map(|c| (c.left, c.right)).collect();
        if x < spans.first()?.0 || x >= spans.last()?.1 {
            return None;
        }
        let t = spans.iter().position(|s| x >= s.0 && x < s.1)?;
        let middle = (spans[t].0 + spans[t].1) / 2.0;
        if t == k || (t > k && x < middle) || (t < k && x > middle) || k >= app.bar_status.ai_tools.len() {
            return Some(false);
        }
        let mut shown: Vec<String> = app.bar_status.ai_tools.iter().map(|t| t.0.clone()).collect();
        let moved = shown.remove(k);
        shown.insert(t.min(shown.len()), moved);
        let mut next = shown.iter();
        let order = ai_settings::display_order(&app.settings)
            .into_iter()
            .map(|key| if shown.contains(&key) { next.next().cloned().unwrap_or(key) } else { key })
            .collect();
        app.settings.ai_order = order;
        ai_settings::apply(&app.settings);
        hold.tool = Some(t);
        BAR_HOLD.set(Some(hold));
        Some(true)
    })
}

/// The press ends: a group that was moved stays where it was put (and is saved); otherwise it
/// was a click. `None` when there was no press on an item of the bar's right.
fn release_bar(hwnd: HWND) -> Option<bool> {
    let hold = BAR_HOLD.take()?;
    unsafe {
        let _ = KillTimer(Some(hwnd), HOLD_TIMER);
        let _ = ReleaseCapture();
    }
    if hold.moving {
        APP.with(|app| {
            if let Ok(mut app) = app.try_borrow_mut()
                && let Some(app) = app.as_mut()
            {
                settings::save(&app.settings);
                set_bar_hover(app, hold.bar, None);
            }
        });
    }
    Some(hold.moving)
}

/// The item under the pointer gets a soft highlight.
fn on_bar_mouse_move(hwnd: HWND, lparam: LPARAM) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let track = APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return false };
        let Some(app) = app.as_mut() else { return false };
        let track = !app.bar_tracking;
        app.bar_tracking = true;
        let hover = bar_item_at(app, hwnd, x);
        match bars::find(app, hwnd) {
            Some(i) if hover != app.extra_bars[i].hover => {
                app.extra_bars[i].hover = hover;
                bars::repaint(app, i);
            }
            Some(_) => {}
            None if hover != app.bar_hover => {
                app.bar_hover = hover;
                repaint_bar(app);
            }
            None => {}
        }
        track
    });
    if track {
        let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
        let _ = unsafe { TrackMouseEvent(&mut tme) };
    }
}

fn on_bar_mouse_leave() {
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        app.bar_tracking = false;
        if app.bar_hover.take().is_some() {
            repaint_bar(app);
        }
        for i in 0..app.extra_bars.len() {
            if app.extra_bars[i].hover.take().is_some() {
                bars::repaint(app, i);
            }
        }
    });
}

/// A click on a bar item opens the matching Windows panel, or the logo's or the application's menu.
fn on_bar_click(hwnd: HWND, lparam: LPARAM) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let item = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().and_then(|a| bar_item_at(a, hwnd, x))));
    match item {
        Some(bar::Item::Logo) => logo_menu(hwnd),
        Some(bar::Item::App) => app_menu(hwnd),
        Some(bar::Item::Devices) => devices_menu(hwnd),
        Some(bar::Item::Notifications) => bell_menu(hwnd),
        Some(bar::Item::Weather) => weather_menu(hwnd),
        Some(bar::Item::Network) => network_menu(hwnd),
        Some(bar::Item::Media) => media_menu(hwnd),
        Some(bar::Item::Ai) => ai_menu(hwnd),
        Some(bar::Item::Desktop(i)) => desktops::go_to(i),
        Some(bar::Item::Tray(i)) => open_tray_app(i),
        Some(bar::Item::TrayMore) => tray_menu(hwnd),
        Some(bar::Item::Hardware) => hardware_menu(hwnd),
        Some(bar::Item::Sound) => sound_menu(hwnd),
        Some(bar::Item::Battery) => battery_menu(hwnd),
        Some(bar::Item::Display) => display_menu(hwnd),
        Some(bar::Item::Clock) => clock_menu(hwnd),
        Some(bar::Item::Tools) => tools::menu(hwnd),
        Some(item) => {
            if let Some(target) = bar::action(item) {
                launch(target);
            }
        }
        None => {}
    }
}

/// A notification-area application's window to the front if it has one; else the application
/// started again, which most such applications answer by showing their window.
///
/// An icon explorer.exe holds for another program (a Windhawk mod's) has no window of its own to
/// show: its menu opens instead, as on the taskbar.
fn open_tray_app(i: usize) {
    let found = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().and_then(|a| a.tray_apps.get(i).map(|t| (t.path.clone(), t.name.clone())))));
    if let Some((path, name)) = found {
        if path.to_lowercase().ends_with("\\explorer.exe") {
            trayuia::show_menu(name);
            return;
        }
        match running::windows_of(&running::item_key(&path)).first() {
            Some(&window) => running::bring_to_front(window),
            None => launch(&path),
        }
    }
}

/// The first notification-area application in the chevron's panel: this plus its index.
const TRAY_APP: usize = 1100;
const TRAY_SETTINGS: usize = 1099;

/// The chevron page's switches: all applications under the chevron, then one per application.
const TRAY_ALL: usize = 1098;
const TRAY_SHOW: usize = 1200;
const PAGE_TRAY_ICONS: usize = 1;

/// The chevron's panel: the notification-area applications that are not on the bar (kept under
/// the chevron, or without room), and a page to choose which ones the bar shows, as Windows does.
fn tray_menu(hwnd: HWND) {
    let mut build = |page: usize| -> panel::Page {
        if page == PAGE_TRAY_ICONS {
            let (apps, under, all) = APP.with(|app| {
                let app = app.try_borrow().ok();
                let Some(app) = app.as_ref().and_then(|a| a.as_ref()) else { return (Vec::new(), Vec::new(), false) };
                let names: Vec<(String, String, Option<Vec<u8>>)> = app.tray_apps.iter().map(|t| (t.name.clone(), t.path.clone(), t.snapshot.clone())).collect();
                (names, app.settings.tray_in_chevron.clone(), app.settings.bar_hidden.iter().any(|k| k == "tray"))
            });
            let mut rows = vec![
                panel::Row::Toggle { id: TRAY_ALL, glyph: Some('\u{E70D}'), text: "Toutes sous le chevron".to_string(), on: all },
                panel::Row::Separator,
                panel::Row::Section("Dans la barre".to_string()),
            ];
            if all {
                rows.push(panel::Row::Note("Ce choix s'applique quand elles ne sont pas toutes sous le chevron".to_string()));
            }
            rows.extend(apps.into_iter().enumerate().map(|(i, (name, path, picture))| panel::Row::App {
                id: TRAY_SHOW + i,
                switch: Some(!under.contains(&path.to_lowercase())),
                path,
                picture,
                text: name,
            }));
            return panel::Page { title: Some("Icônes de la zone de notification".to_string()), rows };
        }
        let hidden: Vec<(usize, String, String, Option<Vec<u8>>)> = APP.with(|app| {
            let app = app.try_borrow().ok();
            let Some(app) = app.as_ref().and_then(|a| a.as_ref()) else { return Vec::new() };
            app.tray_apps
                .iter()
                .enumerate()
                .filter(|(i, _)| !app.bar_cells.iter().any(|c| c.item == bar::Item::Tray(*i)))
                .map(|(i, t)| (i, t.name.clone(), t.path.clone(), t.snapshot.clone()))
                .collect()
        });
        let mut rows = vec![panel::Row::Section("Zone de notification".to_string())];
        if hidden.is_empty() {
            rows.push(panel::Row::Note("Toutes ses icônes sont dans la barre".to_string()));
        }
        rows.extend(
            hidden.into_iter().map(|(i, name, path, picture)| panel::Row::App { id: TRAY_APP + i, path, picture, text: name, switch: None }),
        );
        rows.push(panel::Row::Separator);
        rows.push(panel::Row::Page { page: PAGE_TRAY_ICONS, glyph: Some('\u{E7B3}'), text: "Choisir les icônes de la barre".to_string() });
        rows.push(panel::Row::Command {
            id: TRAY_SETTINGS,
            glyph: Some('\u{E713}'),
            text: "Paramètres de la barre des tâches".to_string(),
            detail: None,
        });
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| {
        APP.with(|app| {
            let Ok(mut app) = app.try_borrow_mut() else { return };
            let Some(app) = app.as_mut() else { return };
            if id == TRAY_ALL {
                let hidden = &mut app.settings.bar_hidden;
                match hidden.iter().position(|k| k == "tray") {
                    Some(at) => {
                        hidden.remove(at);
                    }
                    None => hidden.push("tray".to_string()),
                }
            } else if let Some(t) = id.checked_sub(TRAY_SHOW).and_then(|i| app.tray_apps.get(i)) {
                let path = t.path.to_lowercase();
                let under = &mut app.settings.tray_in_chevron;
                match under.iter().position(|p| *p == path) {
                    Some(at) => {
                        under.remove(at);
                    }
                    None => under.push(path),
                }
            }
            settings::save(&app.settings);
        });
        refresh_bar(true);
    };
    match bar_panel(hwnd, bar::Item::TrayMore, &mut build, &mut toggle) {
        TRAY_SETTINGS => launch("ms-settings:taskbar"),
        id if id >= TRAY_APP => open_tray_app(id - TRAY_APP),
        _ => {}
    }
}

/// A right-click on the logo opens Windows' own menu of the Start button (Windows key + X).
fn on_bar_right_click(hwnd: HWND, lparam: LPARAM) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let item = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().and_then(|a| bar_item_at(a, hwnd, x))));
    // A right-click on a notification-area icon opens its own menu, as on the taskbar.
    if let Some(bar::Item::Tray(i)) = item {
        let name = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().and_then(|a| a.tray_apps.get(i).map(|t| t.name.clone()))));
        if let Some(name) = name {
            trayuia::show_menu(name);
        }
        return;
    }
    if item == Some(bar::Item::Logo) {
        let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() },
            },
        };
        let keys = [key(VK_LWIN, false), key(VK_X, false), key(VK_X, true), key(VK_LWIN, true)];
        unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
        return;
    }
    if item != Some(bar::Item::App) {
        bar_context_menu(hwnd, x, item);
    }
}

const BAR_REMOVE: usize = 1;
const BAR_HIDE_TOOL: usize = 2;
const BAR_RESET: usize = 3;
/// "Add to the bar": this plus the part's index in `BAR_PARTS`.
const BAR_ADD: usize = 10;
/// Shows a group only past a level: this plus 4 times its index in `bar::THRESHOLDS` plus the
/// level's (0: always shown).
const BAR_WHEN: usize = 40;
/// The AI limit alert: this plus the level's index in `alerts::LEVELS` (0: none).
const BAR_ALERT: usize = 60;
/// A user alert's level: this plus 16 times the reading's index in `alerts::METRICS` plus the
/// level's index in its `levels` plus one (0: none).
const BAR_USER_ALERT: usize = 200;
/// A user alert's level typed in: this plus the reading's index in `alerts::METRICS`.
const BAR_USER_ALERT_TYPED: usize = 400;
/// The menu's page of a user alert: this plus the reading's index in `alerts::METRICS`.
const BAR_ALERT_PAGE: usize = 100;
/// The menu's page choosing the hardware readings shown on the bar and in the panel.
const BAR_HW_PAGE: usize = 90;
/// A hardware reading on the bar, switched: this plus its index in `hw::ELEMENTS`.
const BAR_HW_ON_BAR: usize = 500;
/// A hardware reading in the panel, switched: this plus its index in `hw::ELEMENTS`.
const BAR_HW_IN_PANEL: usize = 520;

/// The bar's menu at the pointer: on an item, take it off the bar (an AI cell: also hide its
/// service); elsewhere, put back a part taken off. Both offer the order by default again.
fn bar_context_menu(hwnd: HWND, x: f32, item: Option<bar::Item>) {
    let group = item.and_then(bar::group);
    let user_alerts = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.settings.alerts.clone()))).unwrap_or_default();
    let metrics: Vec<usize> = (0..alerts::METRICS.len()).filter(|&i| Some(alerts::METRICS[i].group) == group).collect();
    let (tool, hidden, below, thresholds, alert) = APP.with(|app| {
        let app = app.try_borrow().ok();
        let Some(app) = app.as_ref().and_then(|a| a.as_ref()) else { return (None, Vec::new(), 0, Default::default(), 0) };
        let tool = if item == Some(bar::Item::Ai) {
            let cells = cells_of(app, hwnd);
            let k = cells.iter().filter(|c| c.item == bar::Item::Ai).position(|c| x >= c.left && x < c.right);
            k.and_then(|i| status_of(app, hwnd).ai_tools.get(i).cloned())
        } else {
            None
        };
        let screen = screen_of(app, hwnd);
        let hidden: Vec<usize> = (0..BAR_PARTS.len()).filter(|&i| !shows_part_on(&app.settings, screen.as_deref(), BAR_PARTS[i].0)).collect();
        let mut rect = RECT::default();
        let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
        (tool, hidden, rect.bottom + (6.0 * app.scale).round() as i32, app.settings.bar_thresholds.clone(), app.settings.ai_alert)
    });
    let when = group.and_then(|g| bar::THRESHOLDS.iter().position(|t| t.0 == g));
    let mut build = |page: usize| -> panel::Page {
        let command = |id: usize, glyph: char, text: String| panel::Row::Command { id, glyph: Some(glyph), text, detail: None };
        // The hardware readings, each on the bar and in the panel or not, on its own.
        if page == BAR_HW_PAGE {
            let (on_bar, hidden) = APP
                .with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| (a.settings.hw_bar.clone(), a.settings.hw_panel_hidden.clone()))))
                .unwrap_or_default();
            let mut rows = vec![panel::Row::Section("Dans la barre".to_string())];
            for (i, (key, name)) in hw::ELEMENTS.iter().enumerate() {
                rows.push(panel::Row::Toggle { id: BAR_HW_ON_BAR + i, glyph: None, text: name.to_string(), on: on_bar.iter().any(|k| k == key) });
            }
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Section("Dans le panneau".to_string()));
            for (i, (key, name)) in hw::ELEMENTS.iter().enumerate() {
                rows.push(panel::Row::Toggle { id: BAR_HW_IN_PANEL + i, glyph: None, text: name.to_string(), on: !hidden.iter().any(|k| k == key) });
            }
            return panel::Page { title: Some("Éléments affichés".to_string()), rows };
        }
        // A reading's alert, beside the menu: its levels, and a field for any other.
        if page >= BAR_ALERT_PAGE {
            let i = page - BAR_ALERT_PAGE;
            let metric = &alerts::METRICS[i];
            let now = user_alerts.get(metric.key).copied();
            let mark = |on: bool| Some(if on { '\u{E73E}' } else { ' ' });
            let side = if metric.kind == alerts::Kind::Below { "Sous" } else { "Au-dessus de" };
            let mut rows = vec![panel::Row::Command { id: BAR_USER_ALERT + 16 * i, glyph: mark(now.is_none()), text: "Aucune".to_string(), detail: None }];
            for (j, level) in metric.levels.iter().enumerate() {
                rows.push(panel::Row::Command {
                    id: BAR_USER_ALERT + 16 * i + j + 1,
                    glyph: mark(now == Some(*level)),
                    text: format!("{side} {}", alerts::level_text(metric.kind, *level)),
                    detail: None,
                });
            }
            // A level of the user's own, not among those offered: shown with its mark.
            if let Some(level) = now.filter(|l| !metric.levels.contains(l)) {
                rows.push(panel::Row::Command {
                    id: BAR_USER_ALERT + 16 * i + 15,
                    glyph: mark(true),
                    text: format!("{side} {}", alerts::level_text(metric.kind, level)),
                    detail: None,
                });
            }
            rows.push(panel::Row::Separator);
            let unit = match metric.kind {
                alerts::Kind::Percent | alerts::Kind::Below => "%",
                alerts::Kind::Celsius => hw::temperature_unit(),
                alerts::Kind::Rate => hw::rate_unit(),
            };
            rows.push(panel::Row::Input { id: BAR_USER_ALERT_TYPED + i, placeholder: format!("Autre niveau, en {unit}, puis Entrée"), value: String::new() });
            return panel::Page { title: Some(metric.name.to_string()), rows };
        }
        let mut rows = Vec::new();
        match group {
            Some(_) => {
                if let Some((_, name)) = &tool {
                    rows.push(command(BAR_HIDE_TOOL, '\u{ED1A}', format!("Masquer {name}")));
                }
                rows.push(command(BAR_REMOVE, '\u{E738}', "Retirer de la barre".to_string()));
                if group == Some("hardware") {
                    rows.push(panel::Row::Page { page: BAR_HW_PAGE, glyph: Some('\u{E7B3}'), text: "Éléments affichés".to_string() });
                }
                if let Some(t) = when {
                    let (key, levels) = bar::THRESHOLDS[t];
                    let now = thresholds.get(key).copied();
                    rows.push(panel::Row::Separator);
                    rows.push(panel::Row::Section("Afficher".to_string()));
                    let mark = |on: bool| Some(if on { '\u{E73E}' } else { ' ' });
                    rows.push(panel::Row::Command { id: BAR_WHEN + 4 * t, glyph: mark(now.is_none()), text: "Toujours".to_string(), detail: None });
                    for (j, level) in levels.iter().enumerate() {
                        let text = if key == "battery" { format!("Sous {level} % de charge") } else { format!("À partir de {level} % d'utilisation") };
                        rows.push(panel::Row::Command { id: BAR_WHEN + 4 * t + j + 1, glyph: mark(now == Some(*level)), text, detail: None });
                    }
                }
                if !metrics.is_empty() {
                    rows.push(panel::Row::Separator);
                    rows.push(panel::Row::Section("Alertes".to_string()));
                    for &i in &metrics {
                        let metric = &alerts::METRICS[i];
                        let state = match user_alerts.get(metric.key) {
                            Some(&level) => {
                                let side = if metric.kind == alerts::Kind::Below { "sous" } else { "dès" };
                                format!("{side} {}", alerts::level_text(metric.kind, level))
                            }
                            None => "aucune".to_string(),
                        };
                        let glyph = if user_alerts.contains_key(metric.key) { '\u{EA8F}' } else { '\u{E7ED}' };
                        rows.push(panel::Row::Page { page: BAR_ALERT_PAGE + i, glyph: Some(glyph), text: format!("{} : {state}", metric.name) });
                    }
                }
                if group == Some("ai") {
                    let mark = |on: bool| Some(if on { '\u{E73E}' } else { ' ' });
                    rows.push(panel::Row::Separator);
                    rows.push(panel::Row::Section("Alerte de quota".to_string()));
                    for (j, level) in alerts::LEVELS.iter().enumerate() {
                        let text = if *level == 0 { "Aucune".to_string() } else { format!("À {level} %") };
                        rows.push(panel::Row::Command { id: BAR_ALERT + j, glyph: mark(alert == *level), text, detail: None });
                    }
                }
            }
            None => {
                rows.push(panel::Row::Section("Ajouter à la barre".to_string()));
                if hidden.is_empty() {
                    rows.push(panel::Row::Note("Tout est déjà affiché".to_string()));
                }
                rows.extend(hidden.iter().map(|&i| command(BAR_ADD + i, BAR_PARTS[i].1, BAR_PARTS[i].2.to_string())));
                // A group shown only past a level may be out of sight now: it can be shown always here.
                for (t, (key, _)) in bar::THRESHOLDS.iter().enumerate() {
                    if let Some(level) = thresholds.get(*key)
                        && let Some(part) = BAR_PARTS.iter().find(|p| p.0 == *key)
                    {
                        let detail = if *key == "battery" { format!("sous {level} %") } else { format!("dès {level} %") };
                        rows.push(panel::Row::Command { id: BAR_WHEN + 4 * t, glyph: Some(part.1), text: format!("{} : toujours", part.2), detail: Some(detail) });
                    }
                }
            }
        }
        rows.push(panel::Row::Separator);
        rows.push(command(BAR_RESET, '\u{E72C}', "Réinitialiser l'ordre de la barre".to_string()));
        panel::Page { title: None, rows }
    };
    let mut at = POINT::default();
    let _ = unsafe { GetCursorPos(&mut at) };
    // The hardware readings' switches act at once, the menu staying open.
    let mut toggle = |id: usize| match id {
        id if (BAR_HW_ON_BAR..BAR_HW_ON_BAR + hw::ELEMENTS.len()).contains(&id) => {
            let key = hw::ELEMENTS[id - BAR_HW_ON_BAR].0;
            change_hw_options(|s| {
                if s.hw_bar.iter().any(|k| k == key) {
                    s.hw_bar.retain(|k| k != key);
                } else {
                    // Kept in the elements' order, whatever the order they were switched on.
                    s.hw_bar.push(key.to_string());
                    s.hw_bar.sort_by_key(|k| hw::ELEMENTS.iter().position(|e| e.0 == k));
                }
            });
        }
        id if (BAR_HW_IN_PANEL..BAR_HW_IN_PANEL + hw::ELEMENTS.len()).contains(&id) => {
            let key = hw::ELEMENTS[id - BAR_HW_IN_PANEL].0;
            change_hw_options(|s| {
                if s.hw_panel_hidden.iter().any(|k| k == key) {
                    s.hw_panel_hidden.retain(|k| k != key);
                } else {
                    s.hw_panel_hidden.push(key.to_string());
                }
            });
        }
        _ => {}
    };
    match panel::show_menu(hwnd, panel::Anchor::Below(POINT { x: at.x, y: below }), &mut build, &mut toggle) {
        BAR_REMOVE => {
            if let Some(g) = group {
                set_part_shown_on(bar_screen(hwnd).as_deref(), g, false);
            }
        }
        BAR_HIDE_TOOL => {
            if let Some((key, _)) = tool {
                ai_settings::hide_service(&key);
            }
        }
        BAR_RESET => reset_bar_order_on(bar_screen(hwnd).as_deref()),
        id if (BAR_ADD..BAR_ADD + BAR_PARTS.len()).contains(&id) => set_part_shown_on(bar_screen(hwnd).as_deref(), BAR_PARTS[id - BAR_ADD].0, true),
        id if (BAR_WHEN..BAR_WHEN + 4 * bar::THRESHOLDS.len()).contains(&id) => {
            let (key, levels) = bar::THRESHOLDS[(id - BAR_WHEN) / 4];
            let level = (id - BAR_WHEN) % 4;
            change_settings(|s| {
                match level {
                    0 => s.bar_thresholds.remove(key),
                    j => s.bar_thresholds.insert(key.to_string(), levels[j - 1]),
                };
            });
            refresh_bar(true);
        }
        id if (BAR_ALERT..BAR_ALERT + alerts::LEVELS.len()).contains(&id) => change_settings(|s| s.ai_alert = alerts::LEVELS[id - BAR_ALERT]),
        id if (BAR_USER_ALERT..BAR_USER_ALERT + 16 * alerts::METRICS.len()).contains(&id) => {
            let metric = &alerts::METRICS[(id - BAR_USER_ALERT) / 16];
            match (id - BAR_USER_ALERT) % 16 {
                0 => change_settings(|s| {
                    s.alerts.remove(metric.key);
                }),
                // The user's own level, picked again: it stays.
                15 => {}
                j => change_settings(|s| {
                    s.alerts.insert(metric.key.to_string(), metric.levels[j - 1]);
                }),
            }
        }
        id if (BAR_USER_ALERT_TYPED..BAR_USER_ALERT_TYPED + alerts::METRICS.len()).contains(&id) => {
            let metric = &alerts::METRICS[id - BAR_USER_ALERT_TYPED];
            match alerts::typed_level(metric.kind, &panel::typed()) {
                Some(level) => change_settings(|s| {
                    s.alerts.insert(metric.key.to_string(), level);
                }),
                None => unsafe {
                    MessageBoxW(
                        Some(hwnd),
                        &HSTRING::from(format!("« {} » n'est pas un niveau possible pour {}.", panel::typed().trim(), metric.name.to_lowercase())),
                        w!("Moorlet"),
                        MB_OK | MB_ICONWARNING | MB_TOPMOST,
                    );
                },
            }
        }
        _ => {}
    }
}

/// Turns Do Not Disturb off when the time it was turned on for has passed; forgets that time when
/// it was turned off another way.
fn end_quiet(app: &mut App) {
    let Some(until) = app.settings.quiet_until else { return };
    if ai::now_ms() >= until {
        app.settings.quiet_until = None;
        settings::save(&app.settings);
        if notifications::quiet() {
            notifications::set_quiet(false);
            notifications::flush();
        }
    } else if !notifications::quiet() {
        app.settings.quiet_until = None;
        settings::save(&app.settings);
    }
}

/// The page choosing the bar's screens: the main one, one of the others, or all of them.
fn screens_page(options: &settings::Settings) -> panel::Page {
    let mode = bars::Mode::of(&options.bar_screens);
    let mark = |on: bool| Some(if on { '\u{E73E}' } else { ' ' });
    let all = bars::screens();
    let main = bars::main_screen(options);
    let mut rows = vec![panel::Row::Section("Un seul écran".to_string())];
    for (i, s) in all.iter().enumerate().take(9) {
        let size = format!("{} × {}", s.area.right - s.area.left, s.area.bottom - s.area.top);
        let text = if s.primary { format!("Écran {} · principal", i + 1) } else { format!("Écran {}", i + 1) };
        let on = matches!(mode, bars::Mode::Primary | bars::Mode::Chosen) && s.monitor == main.monitor;
        let id = if s.primary { LOGO_SCREEN_MODE } else { LOGO_SCREEN_PICK + i };
        rows.push(panel::Row::Action { id, glyph: mark(on), text: format!("{text}   {size}") });
    }
    rows.push(panel::Row::Separator);
    rows.push(panel::Row::Section("Tous les écrans".to_string()));
    rows.push(panel::Row::Action { id: LOGO_SCREEN_MODE + 1, glyph: mark(mode == bars::Mode::Copy), text: "Copie de la barre sur chacun".to_string() });
    rows.push(panel::Row::Action { id: LOGO_SCREEN_MODE + 2, glyph: mark(mode == bars::Mode::Each), text: "Une barre par écran".to_string() });
    rows.push(panel::Row::Note("Chacune nomme l'application de son écran".to_string()));
    panel::Page { title: Some("Écrans de la barre".to_string()), rows }
}

/// Puts the bar on the screens of `mode` (`screen`: the one chosen) and keeps the choice.
fn set_bar_screens(mode: bars::Mode, screen: Option<String>) {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.settings.bar_screens = mode.key().to_string();
            if screen.is_some() {
                app.settings.bar_screen = screen;
            }
            settings::save(&app.settings);
            let full = app.settings.bar_full_width;
            if let Err(e) = set_bar_mode(app, full) {
                eprintln!("bar: {e}");
            }
        }
    });
    refresh_bar(true);
}

/// Changes the options with `change`, then keeps them.
fn change_settings(change: impl FnOnce(&mut settings::Settings)) {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            change(&mut app.settings);
            settings::save(&app.settings);
        }
    });
}

/// Shows a glass panel under bar item `item` (or the logo when the item is not on the bar) and
/// returns the command picked (0 for none). See `panel::show`.
fn bar_panel(hwnd: HWND, item: bar::Item, build: &mut dyn FnMut(usize) -> panel::Page, toggle: &mut dyn FnMut(usize)) -> usize {
    bar_panel_as(hwnd, item, build, toggle, false)
}

/// The same as a menu: compact, its pages opening beside it (see `panel::show_menu`).
fn bar_menu(hwnd: HWND, item: bar::Item, build: &mut dyn FnMut(usize) -> panel::Page, toggle: &mut dyn FnMut(usize)) -> usize {
    bar_panel_as(hwnd, item, build, toggle, true)
}

fn bar_panel_as(hwnd: HWND, item: bar::Item, build: &mut dyn FnMut(usize) -> panel::Page, toggle: &mut dyn FnMut(usize), menu: bool) -> usize {
    // Opened from the dock: above it.
    if let Some(above) = PANEL_ABOVE.take() {
        LAST_PANEL_ITEM.set(Some(item));
        return if menu { panel::show_menu(hwnd, panel::Anchor::Above(above), build, toggle) } else { panel::show(hwnd, panel::Anchor::Above(above), build, toggle) };
    }
    // A click on the item whose panel was open has just closed it: it stays closed.
    if panel::just_closed_by_click() && LAST_PANEL_ITEM.get() == Some(item) {
        return 0;
    }
    LAST_PANEL_ITEM.set(Some(item));
    let at = APP.with(|app| {
        let app = app.try_borrow().ok()?;
        let app = app.as_ref()?;
        let cells = cells_of(app, hwnd);
        let cell = cells.iter().find(|c| c.item == item).or_else(|| cells.iter().find(|c| c.item == bar::Item::Logo))?;
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect).ok()? };
        Some(POINT { x: rect.left + cell.left.round() as i32, y: rect.bottom + (6.0 * app.scale).round() as i32 })
    });
    // The item of a pinned panel, clicked again, closes it.
    let key = format!("{item:?}");
    if panel::close_pinned(&key) {
        return 0;
    }
    panel::pin_key(&key);
    match at {
        Some(at) if menu => panel::show_menu(hwnd, panel::Anchor::Below(at), build, toggle),
        Some(at) => panel::show(hwnd, panel::Anchor::Below(at), build, toggle),
        None => 0,
    }
}

const LOGO_ABOUT: usize = 101;
const LOGO_SETTINGS: usize = 102;
const LOGO_TASKS: usize = 103;
const LOGO_LOCK: usize = 104;
const LOGO_SIGN_OUT: usize = 105;
const LOGO_RESTART: usize = 106;
const LOGO_SHUT_DOWN: usize = 107;
const LOGO_FULL_WIDTH: usize = 108;
const LOGO_WEATHER_PLACE: usize = 109;
const LOGO_AUTOSTART: usize = 110;
const LOGO_ALL_APPS: usize = 111;
const LOGO_DESKTOP: usize = 112;
const LOGO_SLEEP: usize = 113;
const LOGO_QUIT: usize = 114;
const LOGO_DOCK_SIZE: usize = 115;
const LOGO_RESET_ORDER: usize = 116;
const LOGO_DOCK_BADGES: usize = 117;
const LOGO_AI_ALERT: usize = 118;
const LOGO_DOCK_SCREEN: usize = 140;
const LOGO_BAR_AUTOHIDE: usize = 141;
const LOGO_BAR_AUTOFOLD: usize = 142;
const LOGO_LAUNCHER: usize = 143;
/// How large the dock's icon under the pointer grows.
const LOGO_DOCK_MAGNIFY: usize = 144;
/// The dock anchored to the screen's bottom edge, its strip held from the windows.
const LOGO_DOCK_ANCHOR: usize = 145;
/// The Vistalet themes' window, where the dock's icons, the wallpaper and the look are chosen.
const LOGO_THEMES: usize = 146;
/// The Appearance page: the glass level and the blur of the bar and of the dock, and the tint.
const PAGE_LOOK: usize = 16;
/// The options' pages by theme: the bar, the dock, Windows, the weather.
const PAGE_OPT_BAR: usize = 17;
const PAGE_OPT_DOCK: usize = 18;
const PAGE_OPT_WINDOWS: usize = 19;
const PAGE_OPT_WEATHER: usize = 15;
const LOOK_BAR_GLASS: usize = 700;
const LOOK_BAR_BLUR: usize = 701;
const LOOK_DOCK_GLASS: usize = 702;
const LOOK_DOCK_BLUR: usize = 703;
const LOOK_TINT: usize = 704;
/// The Windows key alone opens the launcher.
const LOGO_WIN_KEY: usize = 705;
/// The desktop's icons take the dock's series too.
const LOOK_DESKTOP_ICONS: usize = 706;
/// The bar and the dock shown at all.
const LOGO_BAR_ENABLED: usize = 707;
const LOGO_DOCK_ENABLED: usize = 708;
/// The clock at the dock's end.
const LOGO_DOCK_CLOCK: usize = 709;
/// The clock takes the theme's dial (an analog variant per theme) or Moorlet's.
const LOGO_DOCK_CLOCK_THEME: usize = 716;
/// The clock in figures rather than with hands.
const LOGO_DOCK_CLOCK_DIGITAL: usize = 717;
/// « Réinitialiser » at the end of an options page: this plus the page's place in `RESET_PAGES`.
const LOGO_RESET: usize = 710;
/// The options pages that can be set back to their defaults, and the name each is asked by.
const RESET_PAGES: [(usize, &str); 5] =
    [(PAGE_LOOK, "de l'apparence"), (PAGE_OPT_BAR, "de la barre"), (PAGE_OPT_DOCK, "du dock"), (PAGE_OPT_WINDOWS, "de Windows"), (PAGE_OPT_WEATHER, "de la météo")];

/// The « Réinitialiser » line of options page `page`, after a separator.
fn reset_rows(page: usize) -> [panel::Row; 2] {
    let k = RESET_PAGES.iter().position(|(p, _)| *p == page).unwrap_or(0);
    [panel::Row::Separator, panel::Row::Action { id: LOGO_RESET + k, glyph: Some('\u{E777}'), text: "Réinitialiser".to_string() }]
}
/// The glass levels' names, from the most transparent (see `LEVELS`).
const GLASS_NAMES: [&str; 5] = ["Très transparent", "Transparent", "Équilibré", "Presque opaque", "Opaque"];
/// The bar at the dock's end that shows the desktop.
const LOGO_DOCK_DESKTOP: usize = 147;
/// The delays before the dock and the floating bar hide.
const LOGO_DOCK_DELAY: usize = 148;
const LOGO_BAR_DELAY: usize = 149;
const LOGO_UPDATE: usize = 198;
const LOGO_UPDATE_CHECK: usize = 199;
/// The bar's screens: the main one, a copy or a bar of its own on each (this plus 0, 1, 2), or
/// a screen chosen (`LOGO_SCREEN_PICK` plus its index in `bars::screens`).
const LOGO_SCREEN_MODE: usize = 150;
const LOGO_SCREEN_PICK: usize = 160;
const PAGE_SCREENS: usize = 5;
const LOGO_HIDE_TASKBAR: usize = 119;
/// The profiles page: the field for a new profile's name, the export, then a profile to apply
/// (this plus its index, `PROFILES_SHOWN` at most) and a file to import (likewise).
const PAGE_PROFILES: usize = 4;
const LOGO_PROFILE_NAME: usize = 170;
const LOGO_EXPORT: usize = 171;
const LOGO_PROFILE: usize = 172;
const LOGO_IMPORT: usize = 185;
const PROFILES_SHOWN: usize = 12;
/// The switches of "Show in the bar": this plus the index of the item in `BAR_PARTS`.
const LOGO_SHOW_PART: usize = 120;

/// The logo panel's pages.
// The first page, 0, is the main one.
const PAGE_SHOW: usize = 1;
const PAGE_OPTIONS: usize = 2;
/// The shortcuts' groups, then a group's actions (this plus its index in `shortcuts::groups`;
/// pages from `ai_settings::PAGE_ENTRY` on are taken).
const PAGE_KEYS: usize = 6;
const PAGE_KEY_GROUP: usize = 7;
/// A shortcut's line: this plus the action's index among all of `shortcuts::groups`.
const LOGO_KEY: usize = 6000;

/// The actions of shortcuts group `g`, each with its combination: a click waits for a new one.
fn shortcuts_page(options: &settings::Settings, g: usize) -> panel::Page {
    let groups = shortcuts::groups();
    let Some(group) = groups.get(g) else { return panel::Page { title: None, rows: Vec::new() } };
    let first: usize = groups[..g].iter().map(|g| g.actions.len()).sum();
    let mut rows = Vec::new();
    for (i, action) in group.actions.iter().enumerate() {
        let id = LOGO_KEY + first + i;
        let detail = if panel::listening() == Some(id) {
            "Appuyez sur une combinaison…".to_string()
        } else {
            match options.shortcuts.get(&action.key) {
                Some(&combo) if shortcuts::refused(&action.key) => format!("{} (déjà pris)", shortcuts::combo_text(combo)),
                Some(&combo) => shortcuts::combo_text(combo),
                None => "—".to_string(),
            }
        };
        panel::stays_open(id);
        rows.push(panel::Row::Command { id, glyph: Some(action.glyph), text: action.name.clone(), detail: Some(detail) });
    }
    rows.push(panel::Row::Note("Clic, puis la combinaison · Échap annule · Retour arrière efface".to_string()));
    panel::Page { title: Some(group.name.to_string()), rows }
}

/// Runs the action of a shortcut (see `shortcuts::groups`), as its menu would.
fn run_shortcut(action: &str) {
    let Some(bar) = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.surfaces[BAR].hwnd))) else { return };
    let logo = |id: usize| logo_command(bar, id);
    let window = || running::foreground();
    match action {
        "logo.about" => logo(LOGO_ABOUT),
        "logo.all_apps" => logo(LOGO_ALL_APPS),
        "logo.desktop" => logo(LOGO_DESKTOP),
        "logo.settings" => logo(LOGO_SETTINGS),
        "logo.tasks" => logo(LOGO_TASKS),
        "logo.sleep" => logo(LOGO_SLEEP),
        "logo.restart" => logo(LOGO_RESTART),
        "logo.shut_down" => logo(LOGO_SHUT_DOWN),
        "logo.lock" => logo(LOGO_LOCK),
        "logo.sign_out" => logo(LOGO_SIGN_OUT),
        "logo.quit" => logo(LOGO_QUIT),
        "options.full_width" => logo_toggle(None, LOGO_FULL_WIDTH),
        "options.bar_autohide" => logo_toggle(None, LOGO_BAR_AUTOHIDE),
        "options.bar_autofold" => logo_toggle(None, LOGO_BAR_AUTOFOLD),
        "options.reset_order" => logo_toggle(None, LOGO_RESET_ORDER),
        "options.dock_screen" => logo_toggle(None, LOGO_DOCK_SCREEN),
        "options.dock_badges" => logo_toggle(None, LOGO_DOCK_BADGES),
        "options.hide_taskbar" => logo_toggle(None, LOGO_HIDE_TASKBAR),
        "options.autostart" => logo_toggle(None, LOGO_AUTOSTART),
        // A panel over another one would open inside its loop: the open one stays alone.
        "launcher.show" if panel::is_open() => {}
        "launcher.show" => launcher::show(bar),
        "clipboard.show" if panel::is_open() => {}
        "clipboard.show" => clipboard::show(bar),
        panel if panel.starts_with("panel.") && panel::is_open() => {}
        "panel.logo" => logo_menu(bar),
        "panel.app" => app_menu(bar),
        "panel.notifications" => bell_menu(bar),
        "panel.media" => media_menu(bar),
        "panel.ai" => ai_menu(bar),
        "panel.weather" => weather_menu(bar),
        "panel.clock" => clock_menu(bar),
        "panel.network" => network_menu(bar),
        "panel.hardware" => hardware_menu(bar),
        "panel.sound" => sound_menu(bar),
        "panel.battery" => battery_menu(bar),
        "panel.display" => display_menu(bar),
        "panel.devices" => devices_menu(bar),
        "window.maximize" => layout::maximize(window()),
        zone if zone.starts_with("window.zone.") => {
            if let Some(&(zone, ..)) = zone["window.zone.".len()..].parse::<usize>().ok().and_then(|i| layout::ZONES.get(i)) {
                let window = window();
                if !window.is_invalid() {
                    layout::place(window, zone);
                    running::bring_to_front(window);
                }
            }
        }
        "window.minimize" => unsafe {
            let _ = ShowWindow(window(), SW_MINIMIZE);
        },
        "window.minimize_others" => {
            if let Some((key, _)) = running::app_of(window()) {
                running::minimize_all_but(&key);
            }
        }
        "window.quit" => {
            if let Some((key, _)) = running::app_of(window()) {
                for w in running::windows_of(&key) {
                    unsafe {
                        let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
        "notifications.quiet" => {
            notifications::set_quiet(!notifications::quiet());
            change_settings(|s| s.quiet_until = None);
        }
        "notifications.clear" => {
            notifications::dismiss(notifications::Clear::All, None);
            notifications::flush();
        }
        "notifications.centre" => launch("ms-actioncenter:"),
        "sound.mute" => sound::toggle_mute(),
        "sound.up" | "sound.down" => {
            if let Some(out) = sound::current() {
                let step = if action == "sound.up" { 0.05 } else { -0.05 };
                sound::set_volume((((out.volume + step) * 20.0).round() / 20.0).clamp(0.0, 1.0));
            }
        }
        "sound.mic_mute" => sound::toggle_microphone_mute(),
        "media.play_pause" => media::send(media::Command::PlayPause),
        "media.next" => media::send(media::Command::Next),
        "media.previous" => media::send(media::Command::Previous),
        _ => {}
    }
    refresh_bar(true);
}

/// Makes the shortcuts kept in the settings work, sent to the dock's window.
/// Watches the Windows key, or stops, as the option says.
fn watch_win_key() {
    let state = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| (a.settings.win_key_launcher, a.surfaces[BAR].hwnd))));
    if let Some((on, bar)) = state {
        winkey::set(on, bar);
    }
}

fn register_shortcuts() {
    APP.with(|app| {
        if let Ok(app) = app.try_borrow()
            && let Some(app) = app.as_ref()
        {
            shortcuts::register(app.surfaces[DOCK].hwnd, &app.settings.shortcuts);
        }
    });
}
/// What the bar can leave out: its key in the options, its icon and its name. The AI tools'
/// usage is its own option, which also stops asking for it.
const BAR_PARTS: [(&str, char, &str); 15] = [
    ("tray", '\u{E8A9}', "Applications de la zone de notification"),
    ("hardware", '\u{E9D9}', "Processeur, mémoire et carte graphique"),
    ("devices", '\u{E772}', "Batterie des appareils"),
    ("weather", '\u{E753}', "Météo"),
    ("tools", tools::GLYPH, "Outils"),
    ("media", '\u{EC4F}', "Lecture en cours"),
    ("desktops", '\u{E7C4}', "Bureaux virtuels"),
    ("ai", '\u{E99A}', "Usage des IA"),
    ("display", '\u{E7F4}', "Écran"),
    ("keyboard", '\u{E765}', "Langue du clavier"),
    ("network", '\u{E701}', "Réseau"),
    ("sound", '\u{E767}', "Son"),
    ("battery", '\u{E83F}', "Batterie"),
    ("notifications", '\u{EA8F}', "Notifications"),
    ("clock", '\u{E823}', "Date et heure"),
];

/// Shows or leaves out part `key` of the bar of screen `screen` (its device name), when it has a
/// bar of its own; of the main bar for `None`, where the AI tools' usage is its own option.
/// Redraws the bars.
fn set_part_shown_on(screen: Option<&str>, key: &str, shown: bool) {
    let now = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| shows_part_on(&a.settings, screen, key))));
    if now == Some(shown) {
        return;
    }
    if let Some(screen) = screen {
        // Another screen's own bar: its own list, the AI tools' usage too.
        change_settings(|s| {
            let hidden = parts_mut(s, Some(screen)).0;
            hidden.retain(|k| k != key);
            if !shown {
                hidden.push(key.to_string());
            }
        });
    } else if key == "ai" {
        toggle_ai_usage();
    } else {
        APP.with(|app| {
            if let Ok(mut app) = app.try_borrow_mut()
                && let Some(app) = app.as_mut()
            {
                let hidden = &mut app.settings.bar_hidden;
                hidden.retain(|k| k != key);
                if !shown {
                    hidden.push(key.to_string());
                }
                settings::save(&app.settings);
            }
        });
    }
    refresh_bar(true);
}

/// Puts the groups of the right of bar `screen`'s own bar (the main bar's for `None`) back in
/// their order by default.
fn reset_bar_order_on(screen: Option<&str>) {
    if let Some(screen) = screen {
        change_settings(|s| {
            parts_mut(s, Some(screen)).1.clear();
            gaps_mut(s, Some(screen)).clear();
        });
        refresh_bar(true);
    } else {
        reset_bar_order();
    }
}

/// Puts the groups of the bar's right back in their order by default.
fn reset_bar_order() {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.settings.bar_order.clear();
            app.settings.bar_gaps.clear();
            settings::save(&app.settings);
            repaint_bar(app);
            bars::refresh(app, true);
        }
    });
}

/// Whether the bar shows part `key`.
fn shows_part(settings: &settings::Settings, key: &str) -> bool {
    if key == "ai" { settings.ai_usage } else { !settings.bar_hidden.iter().any(|k| k == key) }
}

/// Whether the bar of `screen` (its device name; the main bar for `None`) shows part `key`.
fn shows_part_on(settings: &settings::Settings, screen: Option<&str>, key: &str) -> bool {
    match screen {
        None => shows_part(settings, key),
        Some(_) => (key != "ai" || settings.ai_usage) && !parts_of(settings, screen).0.iter().any(|k| k == key),
    }
}

/// The parts left out and the groups' order of the bar of `screen` (the main bar's for `None`).
/// A screen not set yet shows what the main bar shows, less the notification area.
fn parts_of(settings: &settings::Settings, screen: Option<&str>) -> (Vec<String>, Vec<String>) {
    match screen.and_then(|s| settings.screen_bars.get(s)) {
        Some(own) => (own.hidden.clone(), own.order.clone()),
        None if screen.is_some() => {
            let mut hidden = settings.bar_hidden.clone();
            if !hidden.iter().any(|k| k == "tray") {
                hidden.push("tray".to_string());
            }
            (hidden, settings.bar_order.clone())
        }
        None => (settings.bar_hidden.clone(), settings.bar_order.clone()),
    }
}

/// The same, to change; a screen not set yet starts from what it showed.
fn parts_mut<'a>(settings: &'a mut settings::Settings, screen: Option<&str>) -> (&'a mut Vec<String>, &'a mut Vec<String>) {
    match screen {
        Some(screen) => {
            if !settings.screen_bars.contains_key(screen) {
                let (hidden, order) = parts_of(settings, Some(screen));
                let gaps = gaps_of(settings, Some(screen));
                settings.screen_bars.insert(screen.to_string(), settings::ScreenBar { hidden, order, gaps, full_width: None });
            }
            let own = settings.screen_bars.get_mut(screen).expect("just added");
            (&mut own.hidden, &mut own.order)
        }
        None => (&mut settings.bar_hidden, &mut settings.bar_order),
    }
}

/// The spaces between the groups of the bar of `screen` (the main bar's for `None`; a screen not
/// set yet has the main bar's).
fn gaps_of(settings: &settings::Settings, screen: Option<&str>) -> std::collections::BTreeMap<String, f32> {
    match screen.and_then(|s| settings.screen_bars.get(s)) {
        Some(own) => own.gaps.clone(),
        None => settings.bar_gaps.clone(),
    }
}

/// The same, to change; a screen not set yet starts from what it showed.
fn gaps_mut<'a>(settings: &'a mut settings::Settings, screen: Option<&str>) -> &'a mut std::collections::BTreeMap<String, f32> {
    match screen {
        Some(screen) => {
            let _ = parts_mut(settings, Some(screen));
            &mut settings.screen_bars.get_mut(screen).expect("just added").gaps
        }
        None => &mut settings.bar_gaps,
    }
}

/// The screen whose own bar `hwnd` is (its device name), with a bar of its own on each screen;
/// `None` for the main bar, and for a copy, which shows the main bar's.
fn screen_of(app: &App, hwnd: HWND) -> Option<String> {
    if bars::Mode::of(&app.settings.bar_screens) != bars::Mode::Each {
        return None;
    }
    bars::find(app, hwnd).map(|i| app.extra_bars[i].device.clone())
}

/// `screen_of` from outside the app's borrow.
fn bar_screen(hwnd: HWND) -> Option<String> {
    APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().and_then(|a| screen_of(a, hwnd))))
}

/// Highlights `item` on bar `hwnd` (none for `None`) and redraws it.
fn set_bar_hover(app: &mut App, hwnd: HWND, item: Option<bar::Item>) {
    match bars::find(app, hwnd) {
        Some(i) => app.extra_bars[i].hover = item,
        None => app.bar_hover = item,
    }
    repaint_any_bar(app, hwnd);
}

/// Redraws bar `hwnd`, the main one or another screen's.
fn repaint_any_bar(app: &mut App, hwnd: HWND) {
    match bars::find(app, hwnd) {
        Some(i) => bars::repaint(app, i),
        None => repaint_bar(app),
    }
}

/// The logo's panel: about this PC, what the bar shows, Moorlet's options, Windows' tools, then
/// sleep, restart, shut down, lock, sign out (some after a confirmation) and quitting Moorlet.
fn logo_menu(hwnd: HWND) {
    // Opened from another screen's own bar: what it shows is that bar's.
    let logo_screen = bar_screen(hwnd);
    let logo_full = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| bars::full_width_of(a, hwnd)))).unwrap_or(false);
    let mut build = |page: usize| -> panel::Page {
        let options = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.settings.clone()))).unwrap_or_default();
        let command = |id: usize, glyph: char, text: &str| panel::Row::Command { id, glyph: Some(glyph), text: text.to_string(), detail: None };
        match page {
            PAGE_SHOW => panel::Page {
                title: Some("Afficher dans la barre".to_string()),
                rows: BAR_PARTS
                    .iter()
                    .enumerate()
                    .map(|(i, (key, glyph, name))| panel::Row::Toggle {
                        id: LOGO_SHOW_PART + i,
                        glyph: Some(*glyph),
                        text: name.to_string(),
                        on: shows_part_on(&options, logo_screen.as_deref(), key),
                    })
                    .collect(),
            },
            ai_settings::PAGE_LIST => {
                let mut page = ai_settings::list_page(&options);
                page.rows.push(panel::Row::Separator);
                page.rows.push(panel::Row::Action {
                    id: LOGO_AI_ALERT,
                    glyph: Some('\u{E7BA}'),
                    text: if options.ai_alert == 0 { "Alerte de quota : aucune".to_string() } else { format!("Alerte de quota : à {} %", options.ai_alert) },
                });
                page
            }
            PAGE_SCREENS => screens_page(&options),
            PAGE_PROFILES => profiles_page(),
            PAGE_LOOK => look_page(&options),
            PAGE_KEYS => panel::Page {
                title: Some("Raccourcis clavier".to_string()),
                rows: shortcuts::groups()
                    .iter()
                    .enumerate()
                    .map(|(g, group)| panel::Row::Page { page: PAGE_KEY_GROUP + g, glyph: Some(group.glyph), text: group.name.to_string() })
                    .collect(),
            },
            page if (PAGE_KEY_GROUP..PAGE_KEY_GROUP + 8).contains(&page) => shortcuts_page(&options, page - PAGE_KEY_GROUP),
            page if page >= ai_settings::PAGE_ENTRY => ai_settings::entry_page(&options, page - ai_settings::PAGE_ENTRY),
            PAGE_OPTIONS => {
                let rows = vec![
                    panel::Row::Page { page: PAGE_LOOK, glyph: Some('\u{E790}'), text: "Apparence et thèmes".to_string() },
                    panel::Row::Page { page: PAGE_OPT_BAR, glyph: Some('\u{E740}'), text: "Barre".to_string() },
                    panel::Row::Page { page: PAGE_OPT_DOCK, glyph: Some('\u{E71D}'), text: "Dock".to_string() },
                    panel::Row::Page { page: PAGE_OPT_WINDOWS, glyph: Some('\u{E782}'), text: "Windows".to_string() },
                    panel::Row::Page { page: ai_settings::PAGE_LIST, glyph: Some('\u{E99A}'), text: "Fournisseurs d'IA".to_string() },
                    panel::Row::Page { page: PAGE_OPT_WEATHER, glyph: Some('\u{E706}'), text: "Météo".to_string() },
                    panel::Row::Separator,
                    panel::Row::Page { page: PAGE_PROFILES, glyph: Some('\u{E8F1}'), text: "Profils et sauvegarde".to_string() },
                    panel::Row::Toggle { id: LOGO_UPDATE_CHECK, glyph: Some('\u{E895}'), text: "Rechercher les mises à jour".to_string(), on: options.update_check },
                ];
                panel::Page { title: Some("Réglages de Moorlet".to_string()), rows }
            }
            PAGE_OPT_BAR => panel::Page {
                title: Some("Barre".to_string()),
                rows: vec![
                    panel::Row::Toggle { id: LOGO_BAR_ENABLED, glyph: Some('\u{E7C4}'), text: "Afficher la barre".to_string(), on: options.bar_enabled },
                    panel::Row::Separator,
                    panel::Row::Toggle { id: LOGO_FULL_WIDTH, glyph: Some('\u{E740}'), text: "Sur toute la largeur de l'écran".to_string(), on: logo_full },
                    panel::Row::Page { page: PAGE_SCREENS, glyph: Some('\u{E7F4}'), text: "Écrans de la barre".to_string() },
                    panel::Row::Page { page: PAGE_SHOW, glyph: Some('\u{E7B3}'), text: "Éléments affichés".to_string() },
                    panel::Row::Action { id: LOGO_RESET_ORDER, glyph: Some('\u{E72C}'), text: "Réinitialiser l'ordre".to_string() },
                    panel::Row::Separator,
                    panel::Row::Section("Masquage".to_string()),
                    // Spanning the screen, the bar hides; floating, it folds.
                    if logo_full {
                        panel::Row::Toggle { id: LOGO_BAR_AUTOHIDE, glyph: Some('\u{E8A0}'), text: "Masquer automatiquement".to_string(), on: options.bar_autohide }
                    } else {
                        panel::Row::Toggle { id: LOGO_BAR_AUTOFOLD, glyph: Some('\u{E73F}'), text: "Réduire automatiquement".to_string(), on: options.bar_autofold }
                    },
                    delay_slider(LOGO_BAR_DELAY, options.bar_hide_delay),
                ]
                .into_iter()
                .chain(reset_rows(PAGE_OPT_BAR))
                .collect(),
            },
            PAGE_OPT_DOCK => {
                let mut rows = vec![
                    panel::Row::Toggle { id: LOGO_DOCK_ENABLED, glyph: Some('\u{E7C4}'), text: "Afficher le dock".to_string(), on: options.dock_enabled },
                    panel::Row::Separator,
                    panel::Row::Section("Taille des icônes".to_string()),
                    panel::Row::Slider {
                        id: LOGO_DOCK_SIZE,
                        glyph: Some('\u{E71D}'),
                        value: (options.dock_icon.clamp(settings::DOCK_ICON_MIN, settings::DOCK_ICON_MAX) - settings::DOCK_ICON_MIN) as f32
                            / (settings::DOCK_ICON_MAX - settings::DOCK_ICON_MIN) as f32,
                        range: Some((settings::DOCK_ICON_MIN as f32, settings::DOCK_ICON_MAX as f32, " px")),
                        label: None,
                    },
                    panel::Row::Section("Grossissement au survol".to_string()),
                    panel::Row::Slider {
                        id: LOGO_DOCK_MAGNIFY,
                        glyph: Some('\u{E8A3}'),
                        value: (options.dock_magnify.clamp(settings::DOCK_MAGNIFY_MIN, settings::DOCK_MAGNIFY_MAX) - settings::DOCK_MAGNIFY_MIN) as f32
                            / (settings::DOCK_MAGNIFY_MAX - settings::DOCK_MAGNIFY_MIN) as f32,
                        range: Some((settings::DOCK_MAGNIFY_MIN as f32, settings::DOCK_MAGNIFY_MAX as f32, " %")),
                        label: None,
                    },
                    panel::Row::Separator,
                    panel::Row::Toggle { id: LOGO_DOCK_BADGES, glyph: Some('\u{EA8F}'), text: "Nombre de notifications sur les icônes".to_string(), on: options.dock_badges },
                    panel::Row::Toggle { id: LOGO_DOCK_SCREEN, glyph: Some('\u{E7F4}'), text: "Seulement les fenêtres de son écran".to_string(), on: options.dock_this_screen },
                    panel::Row::Toggle { id: LOGO_DOCK_CLOCK, glyph: Some('\u{E917}'), text: "Horloge au bout du dock".to_string(), on: options.dock_clock },
                    panel::Row::Toggle { id: LOGO_DOCK_CLOCK_THEME, glyph: Some('\u{E790}'), text: "Cadran du thème".to_string(), on: options.dock_clock_theme },
                    panel::Row::Toggle { id: LOGO_DOCK_CLOCK_DIGITAL, glyph: Some('\u{E8EF}'), text: "Affichage numérique".to_string(), on: options.dock_clock_digital },
                    panel::Row::Toggle { id: LOGO_DOCK_ANCHOR, glyph: Some('\u{E8A9}'), text: "Ancré en bas de l'écran".to_string(), on: options.dock_anchored },
                    panel::Row::Note("Sa place est réservée : les fenêtres agrandies s'arrêtent au-dessus".to_string()),
                ];
                // Only while the dock stands in for the taskbar.
                if options.hide_taskbar {
                    rows.push(panel::Row::Toggle {
                        id: LOGO_DOCK_DESKTOP,
                        glyph: Some('\u{E7F4}'),
                        text: "Bouton « Afficher le bureau » au bout du dock".to_string(),
                        on: options.dock_desktop,
                    });
                }
                rows.push(panel::Row::Separator);
                rows.push(panel::Row::Section("Masquage".to_string()));
                rows.push(delay_slider(LOGO_DOCK_DELAY, options.dock_hide_delay));
                rows.extend(reset_rows(PAGE_OPT_DOCK));
                panel::Page { title: Some("Dock".to_string()), rows }
            }
            PAGE_OPT_WINDOWS => panel::Page {
                title: Some("Windows".to_string()),
                rows: vec![
                    panel::Row::Toggle { id: LOGO_HIDE_TASKBAR, glyph: Some('\u{E75B}'), text: "Remplacer la barre des tâches".to_string(), on: options.hide_taskbar },
                    panel::Row::Toggle {
                        id: LOGO_WIN_KEY,
                        glyph: Some('\u{E721}'),
                        text: "Touche Windows : recherche d'applications".to_string(),
                        on: options.win_key_launcher,
                    },
                    panel::Row::Toggle { id: LOGO_AUTOSTART, glyph: Some('\u{E7E8}'), text: "Ouvrir à l'ouverture de session".to_string(), on: autostart::enabled() },
                    panel::Row::Page { page: PAGE_KEYS, glyph: Some('\u{E765}'), text: "Raccourcis clavier".to_string() },
                ]
                .into_iter()
                .chain(reset_rows(PAGE_OPT_WINDOWS))
                .collect(),
            },
            PAGE_OPT_WEATHER => {
                let mut rows = vec![panel::Row::Toggle { id: LOCATION_TOGGLE, glyph: Some('\u{E81D}'), text: "Utiliser ma position".to_string(), on: options.weather_use_location }];
                if options.weather_use_location && weather::location_access() == weather::LocationAccess::Denied {
                    rows.push(panel::Row::Note("Localisation désactivée dans Windows : ville choisie".to_string()));
                    rows.push(command(LOCATION_SETTINGS, '\u{E713}', "Paramètres de localisation…"));
                }
                let place = options.weather_place.as_ref().map(|p| p.name.split(',').next().unwrap_or("").trim().to_string());
                rows.push(panel::Row::Command {
                    id: LOGO_WEATHER_PLACE,
                    glyph: Some('\u{E707}'),
                    text: "Ville de la météo…".to_string(),
                    detail: Some(place.unwrap_or_else(|| "aucune".to_string())),
                });
                rows.extend(reset_rows(PAGE_OPT_WEATHER));
                panel::Page { title: Some("Météo".to_string()), rows }
            }
            _ => {
                let user = std::env::var("USERNAME").unwrap_or_default();
                let sign_out = if user.is_empty() { "Se déconnecter…".to_string() } else { format!("Se déconnecter ({user})…") };
                let mut rows = match update::state() {
                    update::State::Available(r) => vec![
                        panel::Row::Command { id: LOGO_UPDATE, glyph: Some('\u{E896}'), text: format!("Mise à jour {} disponible", r.version), detail: None },
                        panel::Row::Separator,
                    ],
                    update::State::Downloading(v) => vec![panel::Row::Note(format!("Téléchargement de Moorlet {v}…")), panel::Row::Separator],
                    update::State::Failed(e) => vec![panel::Row::Note(format!("Mise à jour impossible : {e}")), panel::Row::Separator],
                    update::State::Idle => Vec::new(),
                };
                rows.extend(vec![
                        command(LOGO_ABOUT, '\u{E946}', "À propos de ce PC"),
                        panel::Row::Separator,
                        panel::Row::Page { page: PAGE_OPTIONS, glyph: Some('\u{E771}'), text: "Réglages de Moorlet".to_string() },
                        panel::Row::Page { page: PAGE_SHOW, glyph: Some('\u{E7B3}'), text: "Afficher dans la barre".to_string() },
                        panel::Row::Page { page: PAGE_KEYS, glyph: Some('\u{E765}'), text: "Raccourcis clavier".to_string() },
                        panel::Row::Separator,
                        command(LOGO_LAUNCHER, '\u{E721}', "Rechercher une application…"),
                        command(LOGO_ALL_APPS, '\u{E71D}', "Toutes les applications"),
                        command(LOGO_DESKTOP, '\u{E7F4}', "Afficher le bureau"),
                        command(LOGO_SETTINGS, '\u{E713}', "Paramètres Windows"),
                        command(LOGO_TASKS, '\u{E9D9}', "Gestionnaire des tâches"),
                        panel::Row::Separator,
                        command(LOGO_SLEEP, '\u{E708}', "Mettre en veille"),
                        command(LOGO_RESTART, '\u{E777}', "Redémarrer…"),
                        command(LOGO_SHUT_DOWN, '\u{E7E8}', "Arrêter…"),
                        panel::Row::Separator,
                        command(LOGO_LOCK, '\u{E72E}', "Verrouiller l'écran"),
                        panel::Row::Command { id: LOGO_SIGN_OUT, glyph: Some('\u{E748}'), text: sign_out, detail: None },
                        panel::Row::Separator,
                        command(LOGO_QUIT, '\u{E711}', "Quitter Moorlet"),
                ]);
                panel::Page { title: None, rows }
            }
        }
    };
    let mut toggle = |id: usize| logo_toggle(logo_screen.as_deref(), id);
    let picked = bar_menu(hwnd, bar::Item::Logo, &mut build, &mut toggle);
    // The shortcuts set while the menu was open now work (they wait while one is pressed).
    register_shortcuts();
    logo_command(hwnd, picked);
}

/// A switch or an action of the logo menu, from the bar of screen `logo_screen`.
fn logo_toggle(logo_screen: Option<&str>, id: usize) {
    match id {
        id if ai_settings::owns(id) => ai_settings::toggle(id),
        id if id >= LOGO_KEY => {
            let actions: Vec<String> = shortcuts::groups().into_iter().flat_map(|g| g.actions).map(|a| a.key).collect();
            let Some(action) = actions.get(id - LOGO_KEY) else { return };
            match panel::pressed() {
                Some(combo) => change_settings(|s| shortcuts::assign(&mut s.shortcuts, action, combo)),
                // The line was clicked: it waits for the combination, which must reach the panel.
                None => {
                    shortcuts::suspend();
                    panel::listen(id);
                }
            }
        }
        LOGO_DOCK_SIZE => {
            let (low, high) = (settings::DOCK_ICON_MIN as f32, settings::DOCK_ICON_MAX as f32);
            set_dock_icon((low + panel::slid() * (high - low)).round() as u32);
        }
        LOGO_DOCK_MAGNIFY => {
            let (low, high) = (settings::DOCK_MAGNIFY_MIN as f32, settings::DOCK_MAGNIFY_MAX as f32);
            set_dock_magnify((low + panel::slid() * (high - low)).round() as u32);
        }
        LOGO_FULL_WIDTH => APP.with(|app| {
            if let Ok(mut app) = app.try_borrow_mut()
                && let Some(app) = app.as_mut()
            {
                // Another screen's own bar: that bar alone.
                if let Some(screen) = logo_screen.as_deref() {
                    let now = app.settings.screen_bars.get(screen).and_then(|o| o.full_width).unwrap_or(app.settings.bar_full_width);
                    let _ = parts_mut(&mut app.settings, Some(screen));
                    if let Some(own) = app.settings.screen_bars.get_mut(screen) {
                        own.full_width = Some(!now);
                    }
                    settings::save(&app.settings);
                    if let Err(e) = bars::arrange(app) {
                        eprintln!("bar: {e}");
                    }
                    return;
                }
                app.settings.bar_full_width = !app.settings.bar_full_width;
                settings::save(&app.settings);
                let full = app.settings.bar_full_width;
                if let Err(e) = set_bar_mode(app, full) {
                    eprintln!("bar: {e}");
                }
            }
        }),
        LOCATION_TOGGLE => on_location_command(id),
        id if (LOGO_SHOW_PART..LOGO_SHOW_PART + BAR_PARTS.len()).contains(&id) => {
            let key = BAR_PARTS[id - LOGO_SHOW_PART].0;
            let shown = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| shows_part_on(&a.settings, logo_screen.as_deref(), key)))).unwrap_or(true);
            set_part_shown_on(logo_screen.as_deref(), key, !shown);
        }
        LOGO_RESET_ORDER => reset_bar_order_on(logo_screen.as_deref()),
        // The full-width bar hides, the floating one folds: each option serves its own kind.
        LOGO_BAR_AUTOHIDE => {
            change_settings(|s| s.bar_autohide = !s.bar_autohide);
            // The strip is held, or left to the windows, as the option now says.
            APP.with(|app| {
                if let Ok(mut app) = app.try_borrow_mut()
                    && let Some(app) = app.as_mut()
                {
                    let full = app.settings.bar_full_width;
                    if let Err(e) = set_bar_mode(app, full) {
                        eprintln!("bar: {e}");
                    }
                }
            });
            refresh_bar(true);
        }
        LOGO_BAR_AUTOFOLD => change_settings(|s| s.bar_autofold = !s.bar_autofold),
        id if (LOGO_SCREEN_MODE..LOGO_SCREEN_MODE + 3).contains(&id) => {
            let mode = [bars::Mode::Primary, bars::Mode::Copy, bars::Mode::Each][id - LOGO_SCREEN_MODE];
            set_bar_screens(mode, None);
        }
        id if (LOGO_SCREEN_PICK..LOGO_SCREEN_PICK + 9).contains(&id) => {
            if let Some(screen) = bars::screens().get(id - LOGO_SCREEN_PICK) {
                set_bar_screens(bars::Mode::Chosen, Some(screen.device.clone()));
            }
        }
        LOGO_DOCK_BADGES => {
            change_settings(|s| s.dock_badges = !s.dock_badges);
            APP.with(|app| {
                if let Ok(mut app) = app.try_borrow_mut()
                    && let Some(app) = app.as_mut()
                {
                    update_badges(app);
                }
            });
        }
        LOGO_AI_ALERT => change_settings(|s| s.ai_alert = alerts::next_level(s.ai_alert)),
        LOGO_DOCK_ANCHOR => {
            change_settings(|s| s.dock_anchored = !s.dock_anchored);
            APP.with(|app| {
                if let Ok(mut app) = app.try_borrow_mut()
                    && let Some(app) = app.as_mut()
                {
                    if app.settings.dock_anchored {
                        // Anchored, it stays shown: its place is kept for it.
                        app.pointer_seen = Instant::now();
                        if app.surfaces[DOCK].hidden.get() {
                            let _ = show_dock(app);
                        }
                    } else {
                        dock_anchor::release();
                    }
                    relay_dock(app);
                }
            });
        }
        LOGO_DOCK_SCREEN => {
            change_settings(|s| s.dock_this_screen = !s.dock_this_screen);
            sync_dock(true, true);
        }
        LOGO_AUTOSTART => autostart::set(!autostart::enabled()),
        LOGO_UPDATE_CHECK => {
            change_settings(|s| s.update_check = !s.update_check);
            let on = APP.with(|app| app.borrow().as_ref().map(|a| a.settings.update_check).unwrap_or(true));
            update::set_enabled(on);
        }
        LOGO_HIDE_TASKBAR => APP.with(|app| {
            if let Ok(mut app) = app.try_borrow_mut()
                && let Some(app) = app.as_mut()
            {
                let options = &mut app.settings;
                options.hide_taskbar = !options.hide_taskbar;
                settings::save(options);
                if options.hide_taskbar {
                    apply_taskbar(options);
                } else {
                    give_taskbar_back(options);
                }
                // The desktop's bar comes and goes with the taskbar.
                relay_dock(app);
            }
        }),
        LOOK_BAR_GLASS => change_look(|s| s.bar_glass = (s.bar_glass + 1) % LEVELS.len() as u8),
        LOOK_DOCK_GLASS => change_look(|s| s.dock_glass = (s.dock_glass + 1) % LEVELS.len() as u8),
        LOOK_BAR_BLUR => change_look(|s| s.bar_blur = !s.bar_blur),
        LOOK_DOCK_BLUR => change_look(|s| s.dock_blur = !s.dock_blur),
        LOOK_TINT => change_look(|s| {
            s.tint = match s.tint.as_str() {
                "dark" => "light",
                "light" => "auto",
                _ => "dark",
            }
            .to_string()
        }),
        LOGO_WIN_KEY => {
            change_settings(|s| s.win_key_launcher = !s.win_key_launcher);
            watch_win_key();
        }
        LOGO_BAR_ENABLED | LOGO_DOCK_ENABLED => set_shown(id == LOGO_BAR_ENABLED),
        LOGO_DOCK_CLOCK => change_dock(|s| {
            s.dock_clock = !s.dock_clock;
            true
        }),
        LOGO_DOCK_CLOCK_THEME | LOGO_DOCK_CLOCK_DIGITAL => {
            change_settings(|s| {
                if id == LOGO_DOCK_CLOCK_THEME {
                    s.dock_clock_theme = !s.dock_clock_theme;
                } else {
                    s.dock_clock_digital = !s.dock_clock_digital;
                }
            });
            // The dial is drawn again.
            refresh_dock_icons();
        }
        id if (LOGO_RESET..LOGO_RESET + RESET_PAGES.len()).contains(&id) => reset_page(RESET_PAGES[id - LOGO_RESET]),
        LOOK_DESKTOP_ICONS => {
            change_settings(|s| s.desktop_icons = !s.desktop_icons);
            sync_desktop_icons(true);
            watch_desktop();
        }
        LOGO_DOCK_DELAY | LOGO_BAR_DELAY => {
            // By tenths of a second.
            let delay = ((panel::slid() * settings::HIDE_DELAY_MAX as f32 / 100.0).round() * 100.0) as u32;
            change_settings(|s| if id == LOGO_DOCK_DELAY { s.dock_hide_delay = delay } else { s.bar_hide_delay = delay });
        }
        LOGO_DOCK_DESKTOP => {
            change_settings(|s| s.dock_desktop = !s.dock_desktop);
            APP.with(|app| {
                if let Ok(mut app) = app.try_borrow_mut()
                    && let Some(app) = app.as_mut()
                {
                    relay_dock(app);
                }
            });
        }
        _ => {}
    }
}

/// A command of the logo menu, picked there or by its shortcut.
fn logo_command(hwnd: HWND, id: usize) {
    let confirm = |question: &str| unsafe {
        MessageBoxW(Some(hwnd), &HSTRING::from(question), w!("Moorlet"), MB_OKCANCEL | MB_ICONQUESTION | MB_TOPMOST) == IDOK
    };
    match id {
        LOGO_ABOUT => launch("ms-settings:about"),
        LOGO_SETTINGS => launch("ms-settings:"),
        LOGO_TASKS => launch("taskmgr.exe"),
        LOGO_ALL_APPS => launch("shell:AppsFolder"),
        LOGO_LAUNCHER => launcher::show(hwnd),
        LOGO_UPDATE => {
            if let Some(r) = update::pending() {
                // A copy not installed by the installer (a build) is closed by it too: the
                // installed Moorlet, up to date, starts in its place.
                let question = if update::installed_here() {
                    format!("Installer Moorlet {} ? Moorlet va se fermer quelques secondes, puis se rouvrir.", r.version)
                } else {
                    format!("Installer Moorlet {} ? Cette copie, qui n'est pas installée, va se fermer ; le Moorlet installé, à jour, démarrera à sa place.", r.version)
                };
                if confirm(&question) {
                    update::install();
                }
            }
        }
        LOGO_DESKTOP => press_with_windows_key(VK_D),
        LOGO_SLEEP => unsafe {
            let _ = windows::Win32::System::Power::SetSuspendState(false, false, false);
        },
        LOGO_LOCK => run("rundll32.exe", "user32.dll,LockWorkStation"),
        LOGO_SIGN_OUT if confirm("Fermer la session maintenant ?") => run("shutdown.exe", "/l"),
        LOGO_RESTART if confirm("Redémarrer l'ordinateur maintenant ?") => run("shutdown.exe", "/r /t 0"),
        LOGO_SHUT_DOWN if confirm("Arrêter l'ordinateur maintenant ?") => run("shutdown.exe", "/s /t 0"),
        LOGO_WEATHER_PLACE => choose_weather_place(hwnd),
        LOGO_THEMES => vistalet_window::open(),
        LOCATION_SETTINGS => on_location_command(LOCATION_SETTINGS),
        LOGO_QUIT => unsafe { PostQuitMessage(0) },
        LOGO_PROFILE_NAME | LOGO_EXPORT => profile_command(hwnd, id),
        id if (LOGO_PROFILE..LOGO_PROFILE + PROFILES_SHOWN).contains(&id) => profile_command(hwnd, id),
        id if (LOGO_IMPORT..LOGO_IMPORT + PROFILES_SHOWN).contains(&id) => profile_command(hwnd, id),
        id if ai_settings::owns(id) => ai_settings::picked(hwnd, id),
        _ => {}
    }
}

/// The profiles page: the saved profiles, a field to save the present options as a new one, then
/// the export and the files of the export folder.
fn profiles_page() -> panel::Page {
    let mut rows = vec![panel::Row::Section("Profils".to_string())];
    for (i, (name, _)) in profiles::list(&profiles::profiles_dir()).into_iter().take(PROFILES_SHOWN).enumerate() {
        rows.push(panel::Row::Command { id: LOGO_PROFILE + i, glyph: Some('\u{E8F1}'), text: name, detail: Some("Appliquer".to_string()) });
    }
    rows.push(panel::Row::Input { id: LOGO_PROFILE_NAME, placeholder: "Nom du nouveau profil, puis Entrée".to_string(), value: String::new() });
    rows.push(panel::Row::Separator);
    rows.push(panel::Row::Section("Sauvegarde".to_string()));
    rows.push(panel::Row::Command { id: LOGO_EXPORT, glyph: Some('\u{E898}'), text: "Exporter vers Documents\\Moorlet".to_string(), detail: None });
    let files = profiles::list(&profiles::exports_dir());
    if files.is_empty() {
        rows.push(panel::Row::Note("Aucun fichier dans Documents\\Moorlet".to_string()));
    }
    for (i, (name, _)) in files.into_iter().take(PROFILES_SHOWN).enumerate() {
        rows.push(panel::Row::Command { id: LOGO_IMPORT + i, glyph: Some('\u{E896}'), text: name, detail: Some("Importer".to_string()) });
    }
    rows.push(panel::Row::Note("Appliquer ou importer relance Moorlet".to_string()));
    panel::Page { title: Some("Profils et sauvegarde".to_string()), rows }
}

/// A command of the profiles page: saving, exporting, applying or importing. A failure shows a
/// message and never ends Moorlet.
fn profile_command(hwnd: HWND, id: usize) {
    let message = |text: &str, flags: MESSAGEBOX_STYLE| unsafe { MessageBoxW(Some(hwnd), &HSTRING::from(text), w!("Moorlet"), flags | MB_TOPMOST) };
    let (options, pinned) = APP
        .with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| (a.settings.clone(), a.pinned.clone()))))
        .unwrap_or_else(|| (settings::load(), apps::load_pinned()));
    match id {
        LOGO_PROFILE_NAME => {
            let name = panel::typed();
            if let Err(e) = profiles::save_profile(&name, &profiles::take(&options, &pinned)) {
                message(&format!("Le profil « {} » n'a pas pu être enregistré : {e}", name.trim()), MB_OK | MB_ICONWARNING);
            }
        }
        LOGO_EXPORT => match profiles::export(&profiles::take(&options, &pinned)) {
            Ok(path) => unsafe {
                let args = HSTRING::from(format!("/select,\"{}\"", path.display()));
                ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, PCWSTR::null(), SW_SHOWNORMAL);
            },
            Err(e) => {
                message(&format!("L'export n'a pas pu être écrit : {e}"), MB_OK | MB_ICONWARNING);
            }
        },
        _ => {
            let (dir, first) = if id >= LOGO_IMPORT { (profiles::exports_dir(), LOGO_IMPORT) } else { (profiles::profiles_dir(), LOGO_PROFILE) };
            let Some((name, path)) = profiles::list(&dir).into_iter().nth(id - first) else { return };
            let snapshot = match profiles::read(&path) {
                Ok(snapshot) => snapshot,
                Err(e) => {
                    message(&e, MB_OK | MB_ICONWARNING);
                    return;
                }
            };
            if message(&format!("Remplacer les réglages actuels par « {name} » et relancer Moorlet ?"), MB_OKCANCEL | MB_ICONQUESTION) != IDOK {
                return;
            }
            let (incoming, incoming_pinned) = (snapshot.settings.clone(), snapshot.pinned.clone());
            match profiles::apply(snapshot, &options, &pinned) {
                Ok(()) => {
                    // The way out saves the in-memory options (giving the taskbar back), which would overwrite the profile just applied.
                    APP.with(|app| {
                        if let Ok(mut app) = app.try_borrow_mut()
                            && let Some(app) = app.as_mut()
                        {
                            app.settings = profiles::merge(&options, incoming);
                            app.pinned = incoming_pinned;
                        }
                    });
                    restart();
                }
                Err(e) => {
                    message(&format!("Les réglages n'ont pas pu être appliqués : {e}"), MB_OK | MB_ICONWARNING);
                }
            }
        }
    }
}

/// Waits, for ten seconds at most, for process `pid` to end.
fn wait_for_exit(pid: u32) {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(process, 10_000);
            let _ = CloseHandle(process);
        }
    }
}

/// Starts a new Moorlet that waits for this one to end, then ends this one: its loop gives the
/// screen's strip and the taskbar back on the way out.
fn restart() {
    let Ok(exe) = std::env::current_exe() else { return };
    let pid = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
    if std::process::Command::new(exe).arg("--after").arg(pid.to_string()).spawn().is_ok() {
        unsafe { PostQuitMessage(0) };
    }
}

/// Sets the dock's icon size, in pixels at 100 %, keeps it, and lays the dock out again.
fn set_dock_icon(size: u32) {
    change_dock(|s| std::mem::replace(&mut s.dock_icon, size) != size);
}

/// Sets how large the dock's icon under the pointer grows, in percent, keeps it, and lays the
/// dock out again.
fn set_dock_magnify(percent: u32) {
    change_dock(|s| std::mem::replace(&mut s.dock_magnify, percent) != percent);
}

/// Applies `change` to the settings; when it reports a change, keeps them and lays the dock out again.
fn change_dock(change: impl FnOnce(&mut settings::Settings) -> bool) {
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        if !change(&mut app.settings) {
            return;
        }
        settings::save(&app.settings);
        if let Err(e) = rebuild_dock(app) {
            eprintln!("dock: {e}");
        }
        let open = running::open_apps();
        update_dots(app, &open, false);
    });
}

/// The Appearance page: for the bar and the dock, how solid the glass is and whether it blurs
/// what lies behind; then the tint of both.
fn look_page(options: &settings::Settings) -> panel::Page {
    let glass = |level: u8| GLASS_NAMES[(level as usize).min(GLASS_NAMES.len() - 1)];
    let tint = match options.tint.as_str() {
        "light" => "claire",
        "auto" => "comme Windows",
        _ => "sombre",
    };
    let theme = options.theme.clone().or_else(|| options.dock_series.as_deref().map(dock_icons::series_name)).unwrap_or_else(|| "aucun".to_string());
    let rows = vec![
        panel::Row::Command { id: LOGO_THEMES, glyph: Some('\u{E771}'), text: "Thèmes…".to_string(), detail: Some(theme) },
        panel::Row::Toggle { id: LOOK_DESKTOP_ICONS, glyph: Some('\u{E7F4}'), text: "Appliquer aussi au Bureau".to_string(), on: options.desktop_icons },
        panel::Row::Note("Raccourcis et icônes de Windows ; décoché, les icônes d'origine reviennent".to_string()),
        panel::Row::Separator,
        panel::Row::Section("Barre".to_string()),
        panel::Row::Action { id: LOOK_BAR_GLASS, glyph: Some('\u{E790}'), text: format!("Verre : {}", glass(options.bar_glass)) },
        panel::Row::Toggle { id: LOOK_BAR_BLUR, glyph: Some('\u{E727}'), text: "Flou derrière la barre".to_string(), on: options.bar_blur },
        panel::Row::Separator,
        panel::Row::Section("Dock".to_string()),
        panel::Row::Action { id: LOOK_DOCK_GLASS, glyph: Some('\u{E790}'), text: format!("Verre : {}", glass(options.dock_glass)) },
        panel::Row::Toggle { id: LOOK_DOCK_BLUR, glyph: Some('\u{E727}'), text: "Flou derrière le dock".to_string(), on: options.dock_blur },
        panel::Row::Separator,
        panel::Row::Action { id: LOOK_TINT, glyph: Some('\u{E793}'), text: format!("Teinte : {tint}") },
        panel::Row::Note("Un thème du catalogue règle aussi ces options".to_string()),
    ]
    .into_iter()
    .chain(reset_rows(PAGE_LOOK))
    .collect();
    panel::Page { title: Some("Apparence et thèmes".to_string()), rows }
}

/// A slider for the delay before the dock or the bar hides, from 0 to `HIDE_DELAY_MAX`.
fn delay_slider(id: usize, delay: u32) -> panel::Row {
    panel::Row::Slider {
        id,
        glyph: None,
        value: delay.min(settings::HIDE_DELAY_MAX) as f32 / settings::HIDE_DELAY_MAX as f32,
        range: Some((0.0, settings::HIDE_DELAY_MAX as f32, " ms")),
        label: Some(if id == LOGO_DOCK_DELAY { "Masquer le dock après" } else { "Masquer la barre après" }.to_string()),
    }
}

/// Lays the dock out again for its present options, its icons kept.
fn relay_dock(app: &mut App) {
    if let Err(e) = rebuild_dock(app) {
        eprintln!("dock: {e}");
    }
    let open = running::open_apps();
    update_dots(app, &open, false);
}

/// The folder of the icon series the dock draws with, if any.
pub(crate) fn dock_series() -> Option<String> {
    APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().and_then(|a| a.settings.dock_series.clone())))
}

/// Lets the user pick a folder of icons (`.ico` or `.png`) as the dock's series; a folder without
/// any is refused with a message.
pub(crate) fn choose_dock_series(hwnd: HWND) {
    let start = dock_series().map(std::path::PathBuf::from).unwrap_or_else(dock_icons::root);
    let Some(folder) = ai_settings::pick_folder(hwnd, Some(&start), "Série d'icônes du dock") else { return };
    if dock_icons::names(&folder).is_empty() {
        unsafe {
            MessageBoxW(
                Some(hwnd),
                &HSTRING::from(format!("« {} » ne contient aucune icône (.ico ou .png).", folder.display())),
                w!("Moorlet"),
                MB_OK | MB_ICONWARNING | MB_TOPMOST,
            );
        }
        return;
    }
    set_dock_icons_only(Some(folder.to_string_lossy().into_owned()));
}

/// Makes `folder` the dock's icon series (none: the applications' own icons) apart from any
/// theme: the theme in use is then no longer whole.
pub(crate) fn set_dock_icons_only(folder: Option<String>) {
    change_settings(|s| {
        s.theme = None;
        s.theme_wallpaper = None;
    });
    set_dock_series(folder);
}

/// The Vistalet theme in use and the name of its wallpaper applied, if any.
pub(crate) fn theme_in_use() -> (Option<String>, Option<String>) {
    APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| (a.settings.theme.clone(), a.settings.theme_wallpaper.clone()))))
        .unwrap_or((None, None))
}

/// Applies downloaded theme `theme`: its icons in the dock, its wallpaper `wallpaper` (by its place
/// among the theme's) on every screen, and its look. The icons and the look are applied even when
/// the wallpaper fails; the reason is returned then.
pub(crate) fn apply_theme(theme: &vistalet::Theme, wallpaper: Option<usize>) -> std::result::Result<(), String> {
    let dir = vistalet::theme_dir(&theme.id);
    // The entry kept with the theme when it was downloaded is the one its files match.
    let theme = vistalet::local(&theme.id).unwrap_or_else(|| theme.clone());
    set_dock_series(Some(dir.to_string_lossy().into_owned()));
    let wall = wallpaper.and_then(|n| theme.wallpapers.get(n));
    let result = match wall {
        Some(w) => vistalet::set_wallpaper(&dir, w),
        None => Ok(()),
    };
    let look = theme.look.clone().unwrap_or_default();
    let applied = wall.filter(|_| result.is_ok()).map(|w| w.name.clone());
    change_look(|s| {
        if let Some(tint) = look.tint.as_deref().filter(|t| ["dark", "light", "auto"].contains(t)) {
            s.tint = tint.to_string();
        }
        if let Some(bar) = &look.bar {
            s.bar_glass = bar.glass.map(|g| g.min(LEVELS.len() as u8 - 1)).unwrap_or(s.bar_glass);
            s.bar_blur = bar.blur.unwrap_or(s.bar_blur);
        }
        if let Some(dock) = &look.dock {
            s.dock_glass = dock.glass.map(|g| g.min(LEVELS.len() as u8 - 1)).unwrap_or(s.dock_glass);
            s.dock_blur = dock.blur.unwrap_or(s.dock_blur);
        }
        s.theme = Some(theme.id.clone());
        if applied.is_some() || wall.is_none() {
            s.theme_wallpaper = applied.clone();
        }
    });
    result
}

/// Makes `folder` the dock's icon series (none: the applications' own icons), keeps it, and draws
/// the dock again.
pub(crate) fn set_dock_series(folder: Option<String>) {
    change_settings(|s| s.dock_series = folder);
    refresh_dock_icons();
    sync_desktop_icons(true);
}

/// Gives the desktop's icons the dock's series when the option asks for it, else their originals
/// back (when Moorlet had changed them). `asked`: the user's doing (a theme, the option), which
/// copies the series' icons again and shows a failure; otherwise (a new shortcut, Moorlet
/// starting) the copies in use serve and a failure is only logged.
fn sync_desktop_icons(asked: bool) {
    let (on, series) = APP
        .with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| (a.settings.desktop_icons, a.settings.dock_series.clone()))))
        .unwrap_or((false, None));
    if !on && !desktop_icons::changed() {
        return;
    }
    let series = series.filter(|_| on).map(std::path::PathBuf::from);
    match desktop_icons::apply(series.as_deref(), asked) {
        Err(e) if asked => {
            let text = HSTRING::from(format!("Les icônes du Bureau n'ont pas toutes pu être changées : {e}"));
            unsafe { MessageBoxW(None, &text, w!("Moorlet"), MB_OK | MB_ICONWARNING | MB_TOPMOST) };
        }
        Err(e) => eprintln!("desktop icons: {e}"),
        Ok(_) => {}
    }
}

/// Sets the options of page `page` (named `name` in the question) back to their defaults, once
/// the user agrees, and applies them.
fn reset_page((page, name): (usize, &str)) {
    let question = HSTRING::from(format!("Remettre les réglages {name} à leurs valeurs de départ ?"));
    if unsafe { MessageBoxW(None, &question, w!("Moorlet"), MB_OKCANCEL | MB_ICONQUESTION | MB_TOPMOST) } != IDOK {
        return;
    }
    let d = settings::Settings::default();
    match page {
        PAGE_LOOK => {
            change_look(|s| {
                (s.bar_glass, s.dock_glass, s.bar_blur, s.dock_blur) = (d.bar_glass, d.dock_glass, d.bar_blur, d.dock_blur);
                s.tint = d.tint.clone();
                s.desktop_icons = d.desktop_icons;
            });
            // The dock's own icons back (the desktop's too); the wallpaper stays.
            set_dock_icons_only(None);
            watch_desktop();
        }
        PAGE_OPT_BAR => {
            APP.with(|app| {
                let Ok(mut app) = app.try_borrow_mut() else { return };
                let Some(app) = app.as_mut() else { return };
                let s = &mut app.settings;
                s.bar_enabled = d.bar_enabled;
                s.bar_full_width = d.bar_full_width;
                s.bar_autohide = d.bar_autohide;
                s.bar_autofold = d.bar_autofold;
                s.bar_hide_delay = d.bar_hide_delay;
                s.bar_width = d.bar_width;
                s.bar_hidden = d.bar_hidden.clone();
                s.bar_order = d.bar_order.clone();
                s.bar_gaps = d.bar_gaps.clone();
                s.bar_screens = d.bar_screens.clone();
                s.bar_screen = d.bar_screen.clone();
                s.screen_bars = d.screen_bars.clone();
                settings::save(&app.settings);
                let _ = bars::turn_on(app);
                if let Err(e) = set_bar_mode(app, d.bar_full_width) {
                    eprintln!("bar: {e}");
                }
            });
            refresh_bar(true);
        }
        PAGE_OPT_DOCK => {
            APP.with(|app| {
                let Ok(mut app) = app.try_borrow_mut() else { return };
                let Some(app) = app.as_mut() else { return };
                let s = &mut app.settings;
                s.dock_enabled = d.dock_enabled;
                s.dock_icon = d.dock_icon;
                s.dock_magnify = d.dock_magnify;
                s.dock_badges = d.dock_badges;
                s.dock_this_screen = d.dock_this_screen;
                s.dock_anchored = d.dock_anchored;
                s.dock_desktop = d.dock_desktop;
                s.dock_hide_delay = d.dock_hide_delay;
                s.dock_clock = d.dock_clock;
                s.dock_clock_theme = d.dock_clock_theme;
                s.dock_clock_digital = d.dock_clock_digital;
                settings::save(&app.settings);
                app.pointer_seen = Instant::now();
                let _ = show_dock(app);
                // Its strip, if it was anchored, goes back to the windows.
                relay_dock(app);
                update_badges(app);
            });
            sync_dock(true, true);
        }
        PAGE_OPT_WINDOWS => {
            APP.with(|app| {
                let Ok(mut app) = app.try_borrow_mut() else { return };
                let Some(app) = app.as_mut() else { return };
                let s = &mut app.settings;
                s.win_key_launcher = d.win_key_launcher;
                s.shortcuts = d.shortcuts.clone();
                if s.hide_taskbar != d.hide_taskbar {
                    s.hide_taskbar = d.hide_taskbar;
                    if s.hide_taskbar {
                        apply_taskbar(s);
                    } else {
                        give_taskbar_back(s);
                    }
                }
                settings::save(&app.settings);
                // The desktop's bar comes and goes with the taskbar.
                relay_dock(app);
            });
            watch_win_key();
            register_shortcuts();
        }
        PAGE_OPT_WEATHER => APP.with(|app| {
            let Ok(mut app) = app.try_borrow_mut() else { return };
            let Some(app) = app.as_mut() else { return };
            app.settings.weather_use_location = d.weather_use_location;
            app.settings.weather_place = d.weather_place.clone();
            app.settings.fahrenheit = d.fahrenheit;
            settings::save(&app.settings);
            weather::set_place(None);
            weather::set_use_location(d.weather_use_location);
        }),
        _ => {}
    }
}

/// Turns the bar (`bar`) or the dock on or off. One of them stays: Moorlet's options open from
/// the bar's logo or from a right click on the dock.
fn set_shown(bar: bool) {
    let refused = APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return false };
        let Some(app) = app.as_mut() else { return false };
        let s = &mut app.settings;
        let (this, other) = if bar { (s.bar_enabled, s.dock_enabled) } else { (s.dock_enabled, s.bar_enabled) };
        if this && !other {
            return true;
        }
        if bar {
            s.bar_enabled = !s.bar_enabled;
        } else {
            s.dock_enabled = !s.dock_enabled;
        }
        settings::save(&app.settings);
        if bar {
            if app.settings.bar_enabled {
                let _ = bars::turn_on(app);
            }
            let full = app.settings.bar_full_width;
            if let Err(e) = set_bar_mode(app, full) {
                eprintln!("bar: {e}");
            }
        } else {
            if app.settings.dock_enabled {
                app.pointer_seen = Instant::now();
                let _ = show_dock(app);
            } else {
                preview::hide(app);
                let _ = hide_dock(app);
            }
            // Anchored, its strip is held or given back with it.
            relay_dock(app);
        }
        false
    });
    if refused {
        let text = if bar {
            "Le dock est désactivé : gardez la barre, ou réactivez d'abord le dock. Sans l'un ni l'autre, les réglages de Moorlet ne seraient plus accessibles."
        } else {
            "La barre est désactivée : gardez le dock, ou réactivez d'abord la barre. Sans l'un ni l'autre, les réglages de Moorlet ne seraient plus accessibles."
        };
        unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Moorlet"), MB_OK | MB_ICONINFORMATION | MB_TOPMOST) };
    } else if bar {
        refresh_bar(true);
    }
}

/// Watches the desktop for new shortcuts while its icons follow the series, or stops.
fn watch_desktop() {
    let state = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| (a.settings.desktop_icons, a.surfaces[BAR].hwnd))));
    if let Some((on, bar)) = state {
        desktop_icons::watch(on, bar);
    }
}

/// Draws the dock's icons again, after a change of series or of an application's icon.
fn refresh_dock_icons() {
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        app.icon_cache.clear();
        if let Err(e) = rebuild_dock(app) {
            eprintln!("dock: {e}");
        }
        let open = running::open_apps();
        update_dots(app, &open, false);
    });
}

/// Presses the Windows key with `key`, as the user would (Windows key + D shows the desktop).
fn press_with_windows_key(key: VIRTUAL_KEY) {
    let input = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    let keys = [input(VK_LWIN, false), input(key, false), input(key, true), input(VK_LWIN, true)];
    unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
}

const BELL_CENTRE: usize = 401;
/// Do Not Disturb: the switch, and for a while (this plus the duration's index in `QUIET_MINUTES`).
const BELL_QUIET: usize = 404;
const BELL_QUIET_FOR: usize = 420;
/// The durations offered for Do Not Disturb, in minutes.
const QUIET_MINUTES: [u64; 4] = [30, 60, 120, 240];
const PAGE_QUIET: usize = 2;
const BELL_SETTINGS: usize = 402;
/// Banner durations offered, in seconds (the choices Windows' own settings offer).
const BANNER_SECONDS: [u32; 6] = [5, 7, 15, 30, 60, 300];
const BELL_DURATION: usize = 410;
/// An application's notifications: its line (opens it) and its "more" line, this plus its index.
const BELL_APP: usize = 4200;
const BELL_MORE: usize = 4250;
/// A notification: this plus its index in the list shown (opens its application).
const BELL_TOAST: usize = 4300;
const PAGE_BANNERS: usize = 1;
/// Clearing: everything, an application's (this plus its index), one notification (this plus
/// its index in the list shown).
const BELL_CLEAR_ALL: usize = 403;
const BELL_CLEAR_APP: usize = 4600;
const BELL_CLEAR_ONE: usize = 4700;
/// How many notifications and applications the panel shows at most.
const BELL_TOASTS: usize = 60;
const BELL_GROUPS: usize = 6;

/// "à l'instant", "12 min", "3 h", else the day.
fn ago(at_ms: u64) -> String {
    let minutes = ai::now_ms().saturating_sub(at_ms) / 60_000;
    match minutes {
        0 => "à l'instant".to_string(),
        1..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => {
            let days = minutes / 1440;
            if days == 1 { "hier".to_string() } else { format!("il y a {days} j") }
        }
    }
}

/// The bell's panel: the notifications Windows keeps, by application, newest first, one each
/// until asked for more; then Windows' notification centre, how long banners stay, and Windows'
/// notification settings.
fn bell_menu(hwnd: HWND) {
    // What the panel shows, for the clicks: the applications, then the notifications.
    let shown = std::cell::RefCell::new((Vec::<String>::new(), Vec::<String>::new()));
    // Their names and titles, for clearing them in Windows' centre.
    let names = std::cell::RefCell::new((Vec::<String>::new(), Vec::<String>::new()));
    let expanded = std::cell::RefCell::new(std::collections::HashSet::<String>::new());
    let mut build = |page: usize| -> panel::Page {
        if page == PAGE_BANNERS {
            let mut seconds = 0u32;
            unsafe {
                let _ = SystemParametersInfoW(SPI_GETMESSAGEDURATION, 0, Some(&mut seconds as *mut u32 as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            }
            let rows = BANNER_SECONDS
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let label = if *s < 60 { format!("{s} secondes") } else { format!("{} minute{}", s / 60, if *s >= 120 { "s" } else { "" }) };
                    // The duration in use carries a check mark.
                    panel::Row::Action { id: BELL_DURATION + i, glyph: (*s == seconds).then_some('\u{E73E}'), text: label }
                })
                .collect();
            return panel::Page { title: Some("Durée des bannières".to_string()), rows };
        }
        if page == PAGE_QUIET {
            let rows = QUIET_MINUTES
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let text = if *m < 60 { format!("Pendant {m} minutes") } else { format!("Pendant {} heure{}", m / 60, if *m >= 120 { "s" } else { "" }) };
                    panel::Row::Command { id: BELL_QUIET_FOR + i, glyph: Some('\u{E916}'), text, detail: None }
                })
                .collect();
            return panel::Page { title: Some("Ne pas déranger".to_string()), rows };
        }
        let toasts = notifications::recent(BELL_TOASTS);
        // The applications in the order of their newest notification.
        let mut apps: Vec<String> = Vec::new();
        for t in &toasts {
            if !apps.contains(&t.app) && apps.len() < BELL_GROUPS {
                apps.push(t.app.clone());
            }
        }
        let quiet = notifications::quiet();
        let mut rows = vec![panel::Row::Toggle { id: BELL_QUIET, glyph: Some('\u{E7ED}'), text: "Ne pas déranger".to_string(), on: quiet }];
        let until = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().and_then(|a| a.settings.quiet_until)));
        match until {
            Some(at) if quiet => rows.push(panel::Row::Note(format!("Se désactive {}", ai::time_until(at)))),
            _ if !quiet => rows.push(panel::Row::Page { page: PAGE_QUIET, glyph: Some('\u{E916}'), text: "Ne pas déranger pendant…".to_string() }),
            _ => {}
        }
        rows.push(panel::Row::Separator);
        let mut toast_apps = Vec::new();
        let (mut app_names, mut titles) = (Vec::new(), Vec::new());
        for (g, app) in apps.iter().enumerate() {
            if g > 0 {
                rows.push(panel::Row::Separator);
            }
            let path = format!("{}{app}", running::APPS_FOLDER);
            let name = apps::display_name(&path);
            // Dismissing an application's line clears all of its notifications.
            panel::dismissible(rows.len(), BELL_CLEAR_APP + g);
            app_names.push(name.clone());
            rows.push(panel::Row::App { id: BELL_APP + g, path, picture: None, text: name, switch: None });
            let own: Vec<&notifications::Toast> = toasts.iter().filter(|t| &t.app == app).collect();
            let open = expanded.borrow().contains(app);
            for t in own.iter().take(if open { 5 } else { 1 }) {
                // Dismissing a notification clears it.
                panel::dismissible(rows.len(), BELL_CLEAR_ONE + toast_apps.len());
                titles.push(t.title.clone());
                rows.push(panel::Row::Message { id: BELL_TOAST + toast_apps.len(), title: t.title.clone(), body: t.body.clone(), time: ago(t.at) });
                toast_apps.push(app.clone());
            }
            if own.len() > 1 && !open {
                rows.push(panel::Row::Action { id: BELL_MORE + g, glyph: Some('\u{E70D}'), text: format!("En afficher {} de plus", own.len() - 1) });
            }
        }
        if apps.is_empty() {
            rows.push(panel::Row::Note("Aucune notification".to_string()));
        }
        *shown.borrow_mut() = (apps, toast_apps);
        *names.borrow_mut() = (app_names, titles);
        rows.push(panel::Row::Separator);
        if !shown.borrow().0.is_empty() {
            rows.push(panel::Row::Command { id: BELL_CLEAR_ALL, glyph: Some('\u{E74D}'), text: "Tout effacer".to_string(), detail: None });
            rows.push(panel::Row::Note("Clic droit ou croix pour effacer une notification".to_string()));
        }
        rows.push(panel::Row::Command { id: BELL_CENTRE, glyph: Some('\u{E91C}'), text: "Ouvrir les notifications Windows".to_string(), detail: None });
        rows.push(panel::Row::Page { page: PAGE_BANNERS, glyph: Some('\u{E823}'), text: "Durée des bannières".to_string() });
        rows.push(panel::Row::Command { id: BELL_SETTINGS, glyph: Some('\u{E713}'), text: "Paramètres des notifications".to_string(), detail: None });
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| {
        if id == BELL_QUIET {
            // Off for good, or on until turned off: no end time either way.
            notifications::set_quiet(!notifications::quiet());
            change_settings(|s| s.quiet_until = None);
        } else if (BELL_DURATION..BELL_DURATION + BANNER_SECONDS.len()).contains(&id) {
            // Windows' own setting (Accessibility > Visual effects > Dismiss notifications after).
            let value = BANNER_SECONDS[id - BELL_DURATION] as usize;
            unsafe {
                let _ = SystemParametersInfoW(SPI_SETMESSAGEDURATION, 0, Some(value as *mut _), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE);
            }
        } else if (BELL_MORE..BELL_TOAST).contains(&id)
            && let Some(app) = shown.borrow().0.get(id - BELL_MORE)
        {
            expanded.borrow_mut().insert(app.clone());
        } else if (BELL_CLEAR_APP..BELL_CLEAR_ONE).contains(&id) {
            // Gone from the panel at once; from Windows once the panel closes (`flush`).
            let g = id - BELL_CLEAR_APP;
            if let (Some(name), Some(app)) = (names.borrow().0.get(g).cloned(), shown.borrow().0.get(g).cloned()) {
                notifications::dismiss(notifications::Clear::App(name), Some(app));
            }
        } else if (BELL_CLEAR_ONE..BELL_CLEAR_ONE + BELL_TOASTS).contains(&id) {
            let k = id - BELL_CLEAR_ONE;
            if let (Some(title), Some(app)) = (names.borrow().1.get(k).cloned(), shown.borrow().1.get(k).cloned()) {
                notifications::dismiss(notifications::Clear::One { title }, Some(app));
            }
        }
    };
    let picked = bar_panel(hwnd, bar::Item::Notifications, &mut build, &mut toggle);
    if picked == BELL_CLEAR_ALL {
        notifications::dismiss(notifications::Clear::All, None);
    }
    if (BELL_QUIET_FOR..BELL_QUIET_FOR + QUIET_MINUTES.len()).contains(&picked) {
        let until = ai::now_ms() + QUIET_MINUTES[picked - BELL_QUIET_FOR] * 60_000;
        notifications::set_quiet(true);
        change_settings(|s| s.quiet_until = Some(until));
    }
    // What was dismissed, now cleared from Windows' centre too.
    notifications::flush();
    let app = match picked {
        BELL_CLEAR_ALL => return,
        BELL_CENTRE => return launch("ms-actioncenter:"),
        BELL_SETTINGS => return launch("ms-settings:notifications"),
        id if (BELL_APP..BELL_MORE).contains(&id) => shown.borrow().0.get(id - BELL_APP).cloned(),
        id if (BELL_TOAST..BELL_CLEAR_APP).contains(&id) => shown.borrow().1.get(id - BELL_TOAST).cloned(),
        _ => None,
    };
    // A notification's application, to the front or started.
    if let Some(app) = app {
        match running::windows_of(&format!("aumid:{app}")).first() {
            Some(&window) => running::bring_to_front(window),
            None => launch(&format!("{}{app}", running::APPS_FOLDER)),
        }
    }
}

const WEATHER_PLACE: usize = 501;
const WEATHER_APP: usize = 502;
const LOCATION_TOGGLE: usize = 503;
const LOCATION_SETTINGS: usize = 504;


fn on_location_command(id: usize) {
    match id {
        LOCATION_TOGGLE => APP.with(|app| {
            if let Ok(mut app) = app.try_borrow_mut()
                && let Some(app) = app.as_mut()
            {
                app.settings.weather_use_location = !app.settings.weather_use_location;
                settings::save(&app.settings);
                weather::set_use_location(app.settings.weather_use_location);
            }
        }),
        LOCATION_SETTINGS => launch("ms-settings:privacy-location"),
        _ => {}
    }
}

const MEDIA_PLAY_PAUSE: usize = 601;
const MEDIA_PREVIOUS: usize = 602;
const MEDIA_NEXT: usize = 603;
const MEDIA_APP: usize = 604;
/// The audio visualizer's switch (see `visualizer`).
const MEDIA_VISUALIZER: usize = 605;

/// "3:07" or "1:02:45".
fn clock_time(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// A readable name for the application a media session names: "Spotify" for
/// `SpotifyAB.SpotifyMusic_…!Spotify` or `Spotify.exe`.
fn media_app_name(app: &str) -> String {
    let name = app.rsplit('!').next().unwrap_or(app);
    let name = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(name);
    let mut c = name.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// What is playing: title, artist and application, the time played, then previous, play/pause
/// and next, which act without closing the panel.
fn media_menu(hwnd: HWND) {
    let mut build = |_: usize| -> panel::Page {
        let Some(m) = media::current() else {
            return panel::Page { title: None, rows: vec![panel::Row::Note("Rien en lecture".to_string())] };
        };
        let mut lines = Vec::new();
        if !m.artist.is_empty() {
            lines.push(m.artist.clone());
        }
        if !m.app.is_empty() {
            lines.push(media_app_name(&m.app));
        }
        let mut rows = vec![panel::Row::Hero { glyph: '\u{EC4F}', title: m.title.clone(), lines }];
        if m.duration > 0.0 {
            let now = m.position_now();
            rows.push(panel::Row::Meter {
                label: clock_time(now),
                value: clock_time(m.duration),
                fraction: (now / m.duration) as f32,
                colour: None,
                detail: None,
            });
        }
        let mut buttons = Vec::new();
        if m.can_previous {
            buttons.push(panel::Button { id: MEDIA_PREVIOUS, glyph: '\u{E892}', primary: false, colour: None });
        }
        buttons.push(panel::Button { id: MEDIA_PLAY_PAUSE, glyph: if m.playing { '\u{E769}' } else { '\u{E768}' }, primary: true, colour: None });
        if m.can_next {
            buttons.push(panel::Button { id: MEDIA_NEXT, glyph: '\u{E893}', primary: false, colour: None });
        }
        rows.push(panel::Row::Buttons(buttons));
        rows.push(panel::Row::Toggle { id: MEDIA_VISUALIZER, glyph: Some('\u{E9D9}'), text: "Visualiseur dans la barre".to_string(), on: visualizer::enabled() });
        if visualizer::enabled() {
            rows.push(panel::Row::Note("Lit tout ce que joue la sortie, appels compris, sans rien garder".to_string()));
        }
        if !m.app.is_empty() {
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Command { id: MEDIA_APP, glyph: Some('\u{E8A7}'), text: "Afficher l'application".to_string(), detail: None });
        }
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| match id {
        MEDIA_PLAY_PAUSE => media::send(media::Command::PlayPause),
        MEDIA_PREVIOUS => media::send(media::Command::Previous),
        MEDIA_NEXT => media::send(media::Command::Next),
        MEDIA_VISUALIZER => visualizer::set_enabled(!visualizer::enabled()),
        _ => {}
    };
    if bar_panel(hwnd, bar::Item::Media, &mut build, &mut toggle) == MEDIA_APP
        && let Some(m) = media::current()
    {
        // Its window to the front: the session names an AppUserModelID (Store apps, browsers)
        // or an executable.
        let keys = [format!("aumid:{}", m.app), m.app.to_lowercase()];
        match keys.iter().find_map(|k| running::windows_of(k).first().copied()) {
            Some(window) => running::bring_to_front(window),
            None => launch(&format!("{}{}", running::APPS_FOLDER, m.app)),
        }
    }
}

const AI_REFRESH: usize = 701;
const AI_TOGGLE: usize = 702;

/// Each AI tool's plan and limit windows: a gauge per window with when it starts again.
fn ai_menu(hwnd: HWND) {
    let mut build = |_: usize| -> panel::Page {
        let usage = ai::current();
        let mut rows = Vec::new();
        for (_, name, mark, r) in ai::ordered(&usage) {
            let r = &r;
            if !rows.is_empty() {
                rows.push(panel::Row::Separator);
            }
            let plan = r.plan.as_deref().map(|p| format!(" · {p}")).unwrap_or_default();
            rows.push(panel::Row::Section(format!("{mark}  {name}{plan}")));
            for w in &r.windows {
                let colour = if w.percent >= 90.0 {
                    Some(panel::RED)
                } else if w.percent >= 70.0 {
                    Some(panel::AMBER)
                } else {
                    None
                };
                rows.push(panel::Row::Meter {
                    label: w.label.clone(),
                    value: format!("{:.0} %", w.percent),
                    fraction: (w.percent / 100.0) as f32,
                    colour,
                    detail: w.resets_at.map(|t| format!("Remise à zéro {}", ai::time_until(t))),
                });
            }
            if let Some(error) = &r.error {
                rows.push(panel::Row::Note(format!("Dernier essai : {error}")));
            }
            if r.updated > 0 {
                let minutes = ai::now_ms().saturating_sub(r.updated) / 60_000;
                let ago = if minutes == 0 { "à l'instant".to_string() } else { format!("il y a {minutes} min") };
                let by = r.source.as_deref().map(|s| format!(" par {s}")).unwrap_or_default();
                rows.push(panel::Row::Note(format!("Lu {ago}{by}")));
            }
        }
        if rows.is_empty() {
            rows.push(panel::Row::Note("Aucun service d'IA connecté sur ce PC".to_string()));
        }
        rows.push(panel::Row::Separator);
        rows.push(panel::Row::Action { id: AI_REFRESH, glyph: Some('\u{E72C}'), text: "Actualiser".to_string() });
        rows.push(panel::Row::Command { id: AI_TOGGLE, glyph: Some('\u{ED1A}'), text: "Masquer l'usage des IA".to_string(), detail: None });
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| {
        if id == AI_REFRESH {
            ai::refresh();
        }
    };
    if bar_panel(hwnd, bar::Item::Ai, &mut build, &mut toggle) == AI_TOGGLE {
        toggle_ai_usage();
    }
}

/// Shows or hides the AI tools' usage, and stops or starts asking for it.
fn toggle_ai_usage() {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.settings.ai_usage = !app.settings.ai_usage;
            settings::save(&app.settings);
            ai::set_enabled(app.settings.ai_usage);
        }
    });
}

/// The weather's panel: conditions in large, today's range, the next hours, then the place, the
/// location option and the Weather app.
fn weather_menu(hwnd: HWND) {
    let mut build = |_: usize| -> panel::Page {
        let options = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.settings.clone()))).unwrap_or_default();
        let mut rows = Vec::new();
        if let Some(w) = weather::current() {
            rows.push(panel::Row::Hero {
                glyph: w.glyph,
                title: format!("{:.0} °  {}", w.temperature, w.description),
                lines: vec![w.place.clone(), format!("Aujourd'hui : min {:.0} °, max {:.0} °", w.low, w.high)],
            });
            if !w.hours.is_empty() {
                rows.push(panel::Row::Columns(
                    w.hours
                        .iter()
                        .map(|(hour, glyph, temperature)| panel::Column { top: format!("{hour} h"), glyph: *glyph, bottom: format!("{temperature:.0} °") })
                        .collect(),
                ));
            }
            rows.push(panel::Row::Separator);
        } else {
            rows.push(panel::Row::Note("Pas encore de météo : choisissez une ville ou autorisez la localisation".to_string()));
        }
        let place = options.weather_place.as_ref().map(|p| p.name.split(',').next().unwrap_or("").trim().to_string());
        rows.push(panel::Row::Command {
            id: WEATHER_PLACE,
            glyph: Some('\u{E707}'),
            text: "Changer de ville…".to_string(),
            detail: Some(place.unwrap_or_else(|| "aucune".to_string())),
        });
        rows.push(panel::Row::Toggle { id: LOCATION_TOGGLE, glyph: Some('\u{E81D}'), text: "Utiliser ma position".to_string(), on: options.weather_use_location });
        if options.weather_use_location && weather::location_access() == weather::LocationAccess::Denied {
            rows.push(panel::Row::Note("Localisation désactivée dans Windows : ville choisie".to_string()));
            rows.push(panel::Row::Command { id: LOCATION_SETTINGS, glyph: Some('\u{E713}'), text: "Paramètres de localisation…".to_string(), detail: None });
        }
        rows.push(panel::Row::Command { id: WEATHER_APP, glyph: Some('\u{E753}'), text: "Ouvrir l'app Météo".to_string(), detail: None });
        rows.push(panel::Row::Note("Données : Open-Meteo.com".to_string()));
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| {
        if id == LOCATION_TOGGLE {
            on_location_command(id);
        }
    };
    match bar_panel(hwnd, bar::Item::Weather, &mut build, &mut toggle) {
        WEATHER_PLACE => choose_weather_place(hwnd),
        LOCATION_SETTINGS => on_location_command(LOCATION_SETTINGS),
        WEATHER_APP => launch("bingweather:"),
        _ => {}
    }
}

const NETWORK_WIFI: usize = 801;
const NETWORK_LIST: usize = 802;
const NETWORK_SETTINGS: usize = 803;
const NETWORK_LEAVE: usize = 804;
const NETWORK_SPEED: usize = 805;
/// A Wi-Fi network: this plus its index in the list shown.
const NETWORK_JOIN: usize = 810;
/// How many Wi-Fi networks the panel shows at most.
const NETWORK_SHOWN: usize = 8;

/// The speed test's lines: its button, its progress, or what it measured.
fn speed_rows() -> Vec<panel::Row> {
    let start = |text: &str| panel::Row::Action { id: NETWORK_SPEED, glyph: Some('\u{EC4A}'), text: text.to_string() };
    // The same line while measuring and after: latency, download, upload, in the order measured.
    let stats = |o: &speedtest::Outcome, active: Option<(usize, f32)>| {
        let stat = |value: Option<String>, name: &str| panel::Stat { value: value.unwrap_or_else(|| "—".to_string()), name: name.to_string() };
        panel::Row::Stats {
            items: vec![
                stat(o.ping.map(|p| format!("{p:.0} ms")), "Latence"),
                stat(o.download.map(speedtest::mbps), "Réception"),
                stat(o.upload.map(speedtest::mbps), "Envoi"),
            ],
            active,
        }
    };
    let server = |o: &speedtest::Outcome| panel::Row::Note(o.server.as_ref().map_or_else(|| "Recherche d'un serveur…".to_string(), |s| format!("Serveur : {s}")));
    match speedtest::state() {
        speedtest::State::Idle => {
            let mut rows = vec![start("Tester le débit")];
            if !speedtest::installed() {
                rows.push(panel::Row::Note("Télécharge Speedtest d'Ookla (1 Mo) et accepte sa licence".to_string()));
            }
            rows
        }
        speedtest::State::Installing => vec![panel::Row::Note("Téléchargement de Speedtest…".to_string())],
        speedtest::State::Running { phase, progress, result } => {
            let (at, label) = match phase.as_str() {
                "download" => (1, "Mesure de la réception…"),
                "upload" => (2, "Mesure de l'envoi…"),
                _ => (0, "Mesure de la latence…"),
            };
            // Where the button will be, what is being measured: the panel keeps its size.
            vec![stats(&result, Some((at, progress))), server(&result), panel::Row::Action { id: 0, glyph: Some('\u{EC4A}'), text: label.to_string() }]
        }
        speedtest::State::Done(outcome) => vec![stats(&outcome, None), server(&outcome), start("Relancer le test")],
        speedtest::State::Failed(message) => vec![panel::Row::Note(format!("Test impossible : {message}")), start("Réessayer")],
    }
}

const CLOCK_CALENDAR: usize = 1101;
const CLOCK_CLOCK: usize = 1102;
const CLOCK_STOP: usize = 1103;
/// A focus session: a countdown that also turns Do Not Disturb on until it ends.
const CLOCK_FOCUS: usize = 1104;
/// A countdown: this plus its index in `timer::CHOICES`.
const CLOCK_TIMER: usize = 1110;
/// An appointment: this plus its index in the list shown.
const CLOCK_EVENT: usize = 1120;
/// How many appointments the panel shows at most.
const CLOCK_EVENTS: usize = 5;

/// The clock's panel: the next appointments, a countdown, and Windows' calendar and clock.
fn clock_menu(hwnd: HWND) {
    let mut build = |p: usize| -> panel::Page {
        // Moorlet's own appointments, the reminders and the online calendars (see `agenda`).
        if p > 0 {
            return agenda::page(p);
        }
        let mut rows = vec![panel::Row::Section("Agenda".to_string())];
        match agenda::events() {
            None => rows.push(panel::Row::Note("Lecture des calendriers…".to_string())),
            Some(Err(_)) => rows.push(panel::Row::Note("Calendriers de Windows inaccessibles".to_string())),
            Some(Ok(events)) if events.is_empty() => rows.push(panel::Row::Note("Aucun rendez-vous dans les 7 jours".to_string())),
            Some(Ok(events)) => {
                let now = ai::now_ms();
                for (i, e) in events.iter().filter(|e| e.end > now).take(CLOCK_EVENTS).enumerate() {
                    let title = if e.title.is_empty() { "Sans titre".to_string() } else { e.title.clone() };
                    rows.push(panel::Row::Message { id: CLOCK_EVENT + i, title, body: e.place.clone(), time: calendar::when(e, now) });
                }
            }
        }
        rows.extend(agenda::links());
        rows.push(panel::Row::Separator);
        rows.push(panel::Row::Section("Minuteur".to_string()));
        match timer::left() {
            Some((left, gone)) => {
                if timer::focused() {
                    rows.push(panel::Row::Note("Concentration : Ne pas déranger jusqu'à la fin".to_string()));
                }
                rows.push(panel::Row::Meter { label: "Temps restant".to_string(), value: timer::text(left), fraction: gone, colour: None, detail: None });
                rows.push(panel::Row::Action { id: CLOCK_STOP, glyph: Some('\u{E71A}'), text: "Arrêter".to_string() });
            }
            None => {
                rows.push(panel::Row::Action { id: CLOCK_FOCUS, glyph: Some('\u{E7ED}'), text: "Concentration · 25 minutes, Ne pas déranger".to_string() });
                for (i, (_, name)) in timer::CHOICES.iter().enumerate() {
                    rows.push(panel::Row::Action { id: CLOCK_TIMER + i, glyph: Some('\u{E916}'), text: name.to_string() });
                }
            }
        }
        rows.push(panel::Row::Separator);
        rows.push(panel::Row::Command { id: CLOCK_CALENDAR, glyph: Some('\u{E787}'), text: "Calendrier de Windows".to_string(), detail: None });
        rows.push(panel::Row::Command { id: CLOCK_CLOCK, glyph: Some('\u{E823}'), text: "Horloge et alarmes".to_string(), detail: None });
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| {
        if agenda::toggle(id) {
            return;
        }
        if id == CLOCK_FOCUS {
            timer::start_focus(timer::FOCUS_MINUTES);
            notifications::set_quiet(true);
            change_settings(|s| s.quiet_until = Some(ai::now_ms() + timer::FOCUS_MINUTES * 60_000));
            notifications::flush();
        } else if id == CLOCK_STOP {
            let was_focus = timer::focused();
            timer::stop();
            if was_focus {
                notifications::set_quiet(false);
                change_settings(|s| s.quiet_until = None);
                notifications::flush();
            }
        } else if (CLOCK_TIMER..CLOCK_TIMER + timer::CHOICES.len()).contains(&id) {
            timer::start(timer::CHOICES[id - CLOCK_TIMER].0);
        }
        refresh_bar(true);
    };
    match bar_panel(hwnd, bar::Item::Clock, &mut build, &mut toggle) {
        // An appointment opens the calendar, as Windows' own clock does.
        id if id == CLOCK_CALENDAR || (CLOCK_EVENT..CLOCK_EVENT + CLOCK_EVENTS).contains(&id) => launch("ms-actioncenter:"),
        CLOCK_CLOCK => launch("ms-clock:"),
        id => agenda::command(hwnd, id),
    }
}

/// The network's panel: the connection in large, the Wi-Fi switch, the list of networks and
/// Windows' network settings.
fn network_menu(hwnd: HWND) {
    network::scan();
    // The networks shown, for the clicks.
    let shown = std::cell::RefCell::new(Vec::<network::Network>::new());
    let mut build = |_: usize| -> panel::Page {
        let c = network::connection();
        let glyph = match (&c.name, c.wifi) {
            (None, _) => '\u{F384}',
            (Some(_), false) => '\u{E839}',
            (Some(_), true) => match c.bars.unwrap_or(5) {
                0 | 1 => '\u{E872}',
                2 => '\u{E873}',
                3 => '\u{E874}',
                _ => '\u{E701}',
            },
        };
        let mut lines = Vec::new();
        if c.name.is_some() {
            lines.push(if c.internet { "Connecté à Internet" } else { "Connecté, sans Internet" }.to_string());
            lines.push(match c.bars {
                Some(b) => format!("Wi-Fi · signal {b} sur 5"),
                None if c.wifi => "Wi-Fi".to_string(),
                None => "Ethernet".to_string(),
            });
        }
        let mut rows = vec![panel::Row::Hero { glyph, title: c.name.clone().unwrap_or_else(|| "Non connecté".to_string()), lines }];
        let wifi = network::wifi_on();
        if let Some(on) = wifi {
            rows.push(panel::Row::Toggle { id: NETWORK_WIFI, glyph: Some('\u{E701}'), text: "Wi-Fi".to_string(), on });
        }
        let networks: Vec<network::Network> = if wifi == Some(true) { network::wifi_networks().into_iter().take(NETWORK_SHOWN).collect() } else { Vec::new() };
        if !networks.is_empty() {
            rows.push(panel::Row::Section("Réseaux Wi-Fi".to_string()));
            let named = networks.iter().any(|n| !n.ssid.is_empty());
            for (i, n) in networks.iter().enumerate().filter(|(_, n)| !n.ssid.is_empty()) {
                let glyph = match n.signal {
                    0..25 => '\u{E872}',
                    25..50 => '\u{E873}',
                    50..75 => '\u{E874}',
                    _ => '\u{E701}',
                };
                let detail = if n.connected {
                    "Connecté"
                } else if n.profile.is_some() {
                    "Enregistré"
                } else if n.secured {
                    "Sécurisé"
                } else {
                    "Ouvert"
                };
                rows.push(panel::Row::Command { id: NETWORK_JOIN + i, glyph: Some(glyph), text: n.ssid.clone(), detail: Some(detail.to_string()) });
            }
            if !named {
                // Windows gives networks' names only to programs allowed to use the location.
                rows.push(panel::Row::Note("Noms masqués : la localisation est refusée".to_string()));
                rows.push(panel::Row::Command { id: LOCATION_SETTINGS, glyph: Some('\u{E713}'), text: "Paramètres de localisation…".to_string(), detail: None });
            }
            if networks.iter().any(|n| n.connected) {
                rows.push(panel::Row::Command { id: NETWORK_LEAVE, glyph: Some('\u{E871}'), text: "Se déconnecter".to_string(), detail: None });
            }
        }
        *shown.borrow_mut() = networks;
        rows.push(panel::Row::Separator);
        rows.extend(speed_rows());
        rows.push(panel::Row::Separator);
        rows.push(panel::Row::Command { id: NETWORK_LIST, glyph: Some('\u{E8FD}'), text: "Autres réseaux…".to_string(), detail: None });
        rows.push(panel::Row::Command { id: NETWORK_SETTINGS, glyph: Some('\u{E713}'), text: "Paramètres Réseau et Internet".to_string(), detail: None });
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| {
        if id == NETWORK_WIFI
            && let Some(on) = network::wifi_on()
        {
            network::set_wifi(!on);
        } else if id == NETWORK_SPEED {
            speedtest::start();
        }
    };
    match bar_panel(hwnd, bar::Item::Network, &mut build, &mut toggle) {
        NETWORK_LIST => launch("ms-availablenetworks:"),
        NETWORK_SETTINGS => launch("ms-settings:network"),
        NETWORK_LEAVE => network::leave(),
        LOCATION_SETTINGS => on_location_command(LOCATION_SETTINGS),
        id if (NETWORK_JOIN..NETWORK_JOIN + NETWORK_SHOWN).contains(&id) => {
            let picked = shown.borrow().get(id - NETWORK_JOIN).cloned();
            match picked {
                Some(n) if n.connected => {}
                // A network joined before: at once with its saved key.
                Some(network::Network { profile: Some(profile), .. }) => network::join(profile),
                // A new one: Windows' own list asks for its key.
                Some(_) => launch("ms-availablenetworks:"),
                None => {}
            }
        }
        _ => {}
    }
}

/// The first of the places offered when a search finds several.
const PLACE_CHOICE: usize = 520;
/// The town field's search (Enter).
const PLACE_SEARCH: usize = 519;

/// Asks for a town in a panel, finds it with Open-Meteo, lets the user pick among several, and
/// keeps it. A search that finds nothing or fails says so in the panel, which opens again.
fn choose_weather_place(hwnd: HWND) {
    let current = APP.with(|app| {
        app.try_borrow().ok().and_then(|a| a.as_ref().and_then(|a| a.settings.weather_place.as_ref().map(|p| p.name.clone()))).unwrap_or_default()
    });
    let mut query = current.split(',').next().unwrap_or("").trim().to_string();
    let mut note: Option<String> = None;
    let places = loop {
        let mut build = |_: usize| -> panel::Page {
            panel::Page {
                title: None,
                rows: vec![
                    panel::Row::Section("Ville de la météo".to_string()),
                    panel::Row::Input { id: PLACE_SEARCH, placeholder: "Ville ou commune".to_string(), value: query.clone() },
                    panel::Row::Note(note.clone().unwrap_or_else(|| "Entrée pour chercher, Échap pour annuler".to_string())),
                ],
            }
        };
        if bar_panel(hwnd, bar::Item::Weather, &mut build, &mut |_| {}) != PLACE_SEARCH {
            return;
        }
        let name = panel::typed().trim().to_string();
        if name.is_empty() {
            return;
        }
        match weather::search(&name) {
            Ok(places) if !places.is_empty() => break places,
            Ok(_) => note = Some(format!("Aucune ville trouvée pour « {name} »")),
            Err(e) => note = Some(format!("La recherche n'a pas abouti : {e}")),
        }
        query = name;
    };
    let place = if places.len() == 1 {
        places[0].clone()
    } else {
        let mut build = |_: usize| -> panel::Page {
            let mut rows = vec![panel::Row::Section("Quelle ville ?".to_string())];
            rows.extend(places.iter().enumerate().map(|(i, p)| panel::Row::Command { id: PLACE_CHOICE + i, glyph: Some('\u{E707}'), text: p.name.clone(), detail: None }));
            panel::Page { title: None, rows }
        };
        match bar_panel(hwnd, bar::Item::Weather, &mut build, &mut |_| {}) {
            id if (PLACE_CHOICE..PLACE_CHOICE + places.len()).contains(&id) => places[id - PLACE_CHOICE].clone(),
            _ => return,
        }
    };
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.settings.weather_place = Some(place.clone());
            settings::save(&app.settings);
        }
    });
    weather::set_place(Some(place));
}

const HARDWARE_TASKS: usize = 1301;

/// A usage share's colour: amber from 70 %, red from 90 %.
fn load_colour(percent: u32) -> Option<windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F> {
    match percent {
        90.. => Some(panel::RED),
        70.. => Some(panel::AMBER),
        _ => None,
    }
}

/// Bytes as gigabytes with a decimal comma, such as "11,2 Go".
fn gigabytes(bytes: u64) -> String {
    format!("{:.1} Go", bytes as f64 / (1u64 << 30) as f64).replace('.', ",")
}

/// A temperature's colour: amber from 75 °C, red from 85 °C.
fn heat_colour(celsius: f64) -> Option<windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F> {
    match celsius {
        c if c >= 85.0 => Some(panel::RED),
        c if c >= 75.0 => Some(panel::AMBER),
        _ => None,
    }
}

/// The ACPI name of a thermal zone ("\_TZ.TZ00", "THM0") as a short name to show.
fn zone_name(acpi: &str) -> String {
    let short = acpi.rsplit(['.', '\\']).next().unwrap_or(acpi).trim_matches('_');
    format!("Zone thermique {short}")
}

thread_local! {
    /// The highest network rates seen since Moorlet started (received, sent), in bytes a
    /// second: the gauges are filled against them.
    static NETWORK_PEAK: Cell<(f64, f64)> = const { Cell::new((1e6, 1e6)) };
}

/// The panel's switches between units.
const HARDWARE_BITS: usize = 1302;
const HARDWARE_FAHRENHEIT: usize = 1303;
/// The panel's switch between the drives' activity and how full they are.
const HARDWARE_DISK_SPACE: usize = 1304;

/// The processor, the memory, the graphics card, the drives, the network's rates and the
/// temperatures as gauges (those the user did not leave out), the time since start, the units,
/// and Task Manager.
fn hardware_menu(hwnd: HWND) {
    let mut build = |_: usize| -> panel::Page {
        let (hidden, disk_space) = APP
            .with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| (a.settings.hw_panel_hidden.clone(), a.settings.disk_space))))
            .unwrap_or_default();
        let shown = |key: &str| !hidden.iter().any(|h| h == key);
        let d = hw::details();
        let p = perf::readings();
        let mut rows = Vec::new();
        // A separator before a section, unless it comes first.
        let section = |rows: &mut Vec<panel::Row>, title: &str| {
            if !rows.is_empty() {
                rows.push(panel::Row::Separator);
            }
            rows.push(panel::Row::Section(title.to_string()));
        };
        if shown("cpu")
            && let Some(cpu) = d.cpu
        {
            rows.push(panel::Row::Meter {
                label: "Processeur".to_string(),
                value: format!("{cpu} %"),
                fraction: cpu as f32 / 100.0,
                colour: load_colour(cpu),
                detail: d.cpu_temperature.map(|t| hw::temperature(t as f64)),
            });
        }
        if shown("ram")
            && let Some((used, total, percent)) = d.memory
        {
            rows.push(panel::Row::Meter {
                label: "Mémoire".to_string(),
                value: format!("{percent} %"),
                fraction: percent as f32 / 100.0,
                colour: load_colour(percent),
                detail: Some(format!("{} sur {}", gigabytes(used), gigabytes(total))),
            });
        }
        if !shown("gpu") {
        } else if let Some(gpu) = &d.gpu {
            let mut detail = Vec::new();
            if !gpu.name.is_empty() {
                detail.push(gpu.name.clone());
            }
            if let Some(t) = gpu.temperature {
                detail.push(hw::temperature(t as f64));
            }
            if let Some((used, total)) = gpu.memory {
                detail.push(format!("{} sur {}", gigabytes(used), gigabytes(total)));
            }
            let load = gpu.load.unwrap_or(0);
            rows.push(panel::Row::Meter {
                label: "Carte graphique".to_string(),
                value: match gpu.load {
                    Some(l) => format!("{l} %"),
                    None => gpu.temperature.map(|t| hw::temperature(t as f64)).unwrap_or_default(),
                },
                fraction: load as f32 / 100.0,
                colour: load_colour(load),
                detail: (!detail.is_empty()).then(|| detail.join(" · ")),
            });
        } else if d.on_battery {
            rows.push(panel::Row::Note("Carte graphique non lue sur batterie, pour la laisser en veille".to_string()));
        }

        // The drives: how busy each is (reading and writing) or how full, as the user chose; the
        // other below.
        if shown("disks") {
            let space = disks::drives();
            // Every drive with a size, and its activity once the counters have it.
            let letters: Vec<String> = if p.drives.is_empty() { space.iter().map(|s| s.letter.clone()).collect() } else { p.drives.iter().map(|d| d.0.clone()).collect() };
            if !letters.is_empty() {
                section(&mut rows, if disk_space { "Disques · espace utilisé" } else { "Disques · activité" });
            }
            for letter in letters {
                let busy = p.drives.iter().find(|d| d.0 == letter).map(|d| d.1);
                let room = space.iter().find(|s| s.letter.eq_ignore_ascii_case(&letter)).filter(|s| s.total > 0);
                let full = room.map(|s| ((s.total - s.free) as f64 * 100.0 / s.total as f64).round() as u32);
                let gauge = if disk_space { full } else { busy };
                let Some(gauge) = gauge else { continue };
                let free = room.map(|s| format!("{} libres sur {}", disks::size_text(s.free), disks::size_text(s.total)));
                let detail = if disk_space {
                    Some([busy.map(|b| format!("Activité {b} %")), free].into_iter().flatten().collect::<Vec<_>>().join(" · "))
                } else {
                    Some([full.map(|f| format!("Rempli à {f} %")), free].into_iter().flatten().collect::<Vec<_>>().join(" · "))
                };
                rows.push(panel::Row::Meter {
                    label: match room.map(|s| s.label.as_str()).filter(|l| !l.is_empty()) {
                        Some(label) => format!("{label} ({letter})"),
                        None => format!("Disque {letter}"),
                    },
                    value: format!("{gauge} %"),
                    fraction: gauge as f32 / 100.0,
                    colour: load_colour(gauge),
                    detail: detail.filter(|d| !d.is_empty()),
                });
            }
        }

        // The network: each way against the highest rate seen since Moorlet started.
        if shown("network")
            && let Some((down, up)) = p.network
        {
            let (peak_down, peak_up) = NETWORK_PEAK.get();
            let peak = (peak_down.max(down), peak_up.max(up));
            NETWORK_PEAK.set(peak);
            section(&mut rows, "Réseau");
            for (label, value, top) in [("Réception", down, peak.0), ("Envoi", up, peak.1)] {
                rows.push(panel::Row::Meter {
                    label: label.to_string(),
                    value: hw::rate(value),
                    fraction: (value / top) as f32,
                    colour: None,
                    // Under 1 Mo/s, the peak is only the gauge's floor: not worth saying.
                    detail: (top > 1e6).then(|| format!("Pic depuis le démarrage de Moorlet : {}", hw::rate(top))),
                });
            }
        }

        // Every temperature Windows or HWiNFO gives.
        let mut heats: Vec<(String, f64)> = Vec::new();
        if let Some(t) = d.cpu_temperature {
            heats.push(("Processeur".to_string(), t as f64));
        }
        if let Some(t) = d.gpu.as_ref().and_then(|g| g.temperature) {
            heats.push(("Carte graphique".to_string(), t as f64));
        }
        heats.extend(p.zones.iter().map(|(name, c)| (zone_name(name), *c)));
        if !shown("temps") {
            heats.clear();
        } else {
            section(&mut rows, "Températures");
            if heats.is_empty() {
                rows.push(panel::Row::Note("Aucun capteur lisible : lancez HWiNFO avec la mémoire partagée".to_string()));
            }
        }
        if rows.is_empty() {
            rows.push(panel::Row::Note("Tout est masqué : clic droit sur la barre pour choisir".to_string()));
        }
        for (label, celsius) in heats {
            rows.push(panel::Row::Meter {
                label,
                value: hw::temperature(celsius),
                fraction: (celsius / 100.0).clamp(0.0, 1.0) as f32,
                colour: heat_colour(celsius),
                detail: None,
            });
        }

        let (days, hours, minutes) = (d.uptime / 86_400, d.uptime / 3_600 % 24, d.uptime / 60 % 60);
        rows.push(panel::Row::Note(match days {
            0 => format!("Allumé depuis {hours} h {minutes:02}"),
            1 => format!("Allumé depuis 1 jour et {hours} h"),
            _ => format!("Allumé depuis {days} jours et {hours} h"),
        }));
        rows.push(panel::Row::Separator);
        let ordering = std::sync::atomic::Ordering::Relaxed;
        rows.push(panel::Row::Toggle { id: HARDWARE_DISK_SPACE, glyph: Some('\u{EDA2}'), text: "Disques : espace utilisé plutôt qu'activité".to_string(), on: disk_space });
        rows.push(panel::Row::Toggle { id: HARDWARE_BITS, glyph: Some('\u{E8AB}'), text: "Débit en mégabits (Mb/s)".to_string(), on: hw::RATE_IN_BITS.load(ordering) });
        rows.push(panel::Row::Toggle { id: HARDWARE_FAHRENHEIT, glyph: Some('\u{E9CA}'), text: "Températures en degrés Fahrenheit".to_string(), on: hw::FAHRENHEIT.load(ordering) });
        rows.push(panel::Row::Command { id: HARDWARE_TASKS, glyph: Some('\u{E9D9}'), text: "Gestionnaire des tâches".to_string(), detail: None });
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| match id {
        HARDWARE_BITS => change_hw_options(|s| s.rate_in_bits = !s.rate_in_bits),
        HARDWARE_FAHRENHEIT => change_hw_options(|s| s.fahrenheit = !s.fahrenheit),
        HARDWARE_DISK_SPACE => change_hw_options(|s| s.disk_space = !s.disk_space),
        _ => {}
    };
    if bar_panel(hwnd, bar::Item::Hardware, &mut build, &mut toggle) == HARDWARE_TASKS {
        launch("taskmgr.exe");
    }
}

/// Hands the hardware readings the options they follow: the units, the readings on the bar, and
/// what the drives show.
fn apply_hw_options(options: &settings::Settings) {
    hw::FAHRENHEIT.store(options.fahrenheit, std::sync::atomic::Ordering::Relaxed);
    hw::RATE_IN_BITS.store(options.rate_in_bits, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut bar) = hw::BAR.lock() {
        *bar = (options.hw_bar.clone(), options.disk_space);
    }
}

/// Changes a hardware option, then shows the bar with it at once.
fn change_hw_options(change: impl FnOnce(&mut settings::Settings)) {
    change_settings(change);
    APP.with(|app| {
        if let Ok(app) = app.try_borrow()
            && let Some(app) = app.as_ref()
        {
            apply_hw_options(&app.settings);
        }
    });
    refresh_bar(true);
}

const SOUND_MUTE: usize = 1402;
const SOUND_MIXER: usize = 1404;
const SOUND_SETTINGS: usize = 1405;
const SOUND_LEVEL: usize = 1406;
const SOUND_MIC_MUTE: usize = 1407;
const SOUND_MIC_LEVEL: usize = 1408;
/// An output to make the default: this plus its index in the list shown.
const SOUND_OUTPUT: usize = 4000;
/// An application's volume: this plus its index in the list shown.
const SOUND_APP: usize = 4100;

/// The speaker glyph for a volume (0 to 1) and mute.
fn speaker_glyph(volume: f32, muted: bool) -> char {
    match (muted, (volume * 100.0).round() as u32) {
        (true, _) => '\u{E74F}',
        (_, 0) => '\u{E992}',
        (_, 1..34) => '\u{E993}',
        (_, 34..67) => '\u{E994}',
        _ => '\u{E995}',
    }
}

/// The sound: the output in use and its volume, the outputs to switch to, the microphone, each
/// application's volume, then the mixer and Windows' sound settings.
fn sound_menu(hwnd: HWND) {
    // The outputs and applications as last shown: the commands' numbers point into them.
    let outputs = std::cell::RefCell::new(Vec::<sound::Device>::new());
    let sessions = std::cell::RefCell::new(Vec::<sound::Session>::new());
    let mut build = |_: usize| -> panel::Page {
        let Some(out) = sound::current() else {
            return panel::Page {
                title: None,
                rows: vec![
                    panel::Row::Note("Aucun périphérique de sortie".to_string()),
                    panel::Row::Command { id: SOUND_SETTINGS, glyph: Some('\u{E713}'), text: "Paramètres du son".to_string(), detail: None },
                ],
            };
        };
        let glyph = speaker_glyph(out.volume, out.muted);
        let level = if out.muted { "Muet".to_string() } else { format!("{} %", (out.volume * 100.0).round()) };
        let mut rows = vec![
            panel::Row::Hero { glyph, title: out.name.clone(), lines: vec![level] },
            panel::Row::Slider { id: SOUND_LEVEL, glyph: Some(glyph), value: out.volume, range: None, label: None },
            panel::Row::Action {
                id: SOUND_MUTE,
                glyph: Some(if out.muted { '\u{E767}' } else { '\u{E74F}' }),
                text: if out.muted { "Rétablir le son" } else { "Couper le son" }.to_string(),
            },
        ];

        // The outputs: the one in use checked; a click makes another the default.
        let found = sound::outputs();
        if found.len() > 1 {
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Section("Sortie".to_string()));
            rows.extend(found.iter().enumerate().map(|(k, d)| panel::Row::Action {
                id: SOUND_OUTPUT + k,
                glyph: Some(if d.default { '\u{E73E}' } else { '\u{E7F5}' }),
                text: d.name.clone(),
            }));
        }
        *outputs.borrow_mut() = found;

        if let Some(mic) = sound::microphone() {
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Section("Entrée".to_string()));
            rows.push(panel::Row::Action {
                id: SOUND_MIC_MUTE,
                glyph: Some(if mic.muted { '\u{EC54}' } else { '\u{E720}' }),
                text: if mic.muted { format!("{} · coupé", mic.name) } else { mic.name.clone() },
            });
            rows.push(panel::Row::Slider { id: SOUND_MIC_LEVEL, glyph: Some('\u{E720}'), value: if mic.muted { 0.0 } else { mic.volume }, range: None, label: None });
        }

        // Each application's volume, by its name.
        let found = sound::sessions();
        if !found.is_empty() {
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Section("Applications".to_string()));
            rows.extend(found.iter().enumerate().map(|(k, s)| panel::Row::Slider {
                id: SOUND_APP + k,
                glyph: None,
                value: if s.muted { 0.0 } else { s.volume },
                range: None,
                label: Some(s.name.clone()),
            }));
        }
        *sessions.borrow_mut() = found;

        rows.push(panel::Row::Separator);
        rows.push(panel::Row::Command { id: SOUND_MIXER, glyph: Some('\u{E767}'), text: "Mélangeur de volume".to_string(), detail: None });
        rows.push(panel::Row::Command { id: SOUND_SETTINGS, glyph: Some('\u{E713}'), text: "Paramètres du son".to_string(), detail: None });
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| match id {
        SOUND_MUTE => sound::toggle_mute(),
        SOUND_LEVEL => sound::set_volume(panel::slid()),
        SOUND_MIC_MUTE => sound::toggle_microphone_mute(),
        SOUND_MIC_LEVEL => sound::set_microphone(panel::slid()),
        SOUND_APP.. => {
            if let Some(s) = sessions.borrow().get(id - SOUND_APP) {
                sound::set_session_volume(&s.id, panel::slid());
            }
        }
        SOUND_OUTPUT.. => {
            if let Some(d) = outputs.borrow().get(id - SOUND_OUTPUT) {
                sound::set_default(&d.id);
            }
        }
        _ => {}
    };
    match bar_panel(hwnd, bar::Item::Sound, &mut build, &mut toggle) {
        SOUND_MIXER => launch("ms-settings:apps-volume"),
        SOUND_SETTINGS => launch("ms-settings:sound"),
        _ => {}
    }
}

const BATTERY_SETTINGS: usize = 1501;

/// The battery's level in large, whether it charges or how long it lasts, the power mode and
/// the energy saver, then Windows' Power & battery settings.
fn battery_menu(hwnd: HWND) {
    let mut build = |_: usize| -> panel::Page {
        let mut rows = Vec::new();
        match power::battery() {
            Some(b) => {
                let tenths = (b.percent / 10).min(9);
                let glyph = char::from_u32(if b.plugged { 0xEBAB } else { 0xE850 } + tenths).unwrap_or('\u{E850}');
                let state = match (b.plugged, b.seconds_left) {
                    (true, _) if b.percent >= 100 => "Branchée, chargée".to_string(),
                    (true, _) => "En charge".to_string(),
                    (false, Some(s)) => format!("Sur batterie · {} restantes", power::duration(s)),
                    (false, None) => "Sur batterie".to_string(),
                };
                let mut lines = vec![state];
                if let Some(mode) = power::mode() {
                    lines.push(format!("Mode : {mode}"));
                }
                rows.push(panel::Row::Hero { glyph, title: format!("{} %", b.percent), lines });
                rows.push(panel::Row::Meter {
                    label: "Charge".to_string(),
                    value: format!("{} %", b.percent),
                    fraction: b.percent as f32 / 100.0,
                    colour: Some(panel::charge_colour(b.percent as f32)),
                    detail: None,
                });
                if b.saver {
                    rows.push(panel::Row::Note("Économiseur d'énergie activé".to_string()));
                }
            }
            None => rows.push(panel::Row::Note("Pas de batterie sur ce PC".to_string())),
        }
        rows.push(panel::Row::Separator);
        rows.push(panel::Row::Command { id: BATTERY_SETTINGS, glyph: Some('\u{E713}'), text: "Paramètres d'alimentation et de batterie".to_string(), detail: None });
        panel::Page { title: None, rows }
    };
    if bar_panel(hwnd, bar::Item::Battery, &mut build, &mut |_| {}) == BATTERY_SETTINGS {
        launch("ms-settings:batterysaver");
    }
}

const DISPLAY_BRIGHTNESS: usize = 1601;
const DISPLAY_NIGHT: usize = 1602;
const DISPLAY_NIGHT_STRENGTH: usize = 1603;
const DISPLAY_NIGHT_SETTINGS: usize = 1604;
const DISPLAY_SETTINGS: usize = 1605;
const DISPLAY_LINK: usize = 1606;
/// An external screen's sliders: this plus eight times its index plus the setting's.
const DISPLAY_SCREEN: usize = 1700;
/// An external screen's inputs: this plus 32 times its index plus the input's.
const DISPLAY_INPUT: usize = 2000;
/// An external screen's page of inputs: this plus its index.
const PAGE_DISPLAY_INPUTS: usize = 10;

/// An external screen's sliders, in order.
const SCREEN_SLIDERS: [(monitors::Feature, char); 3] =
    [(monitors::Feature::Brightness, '\u{E706}'), (monitors::Feature::Contrast, '\u{E7A1}'), (monitors::Feature::Volume, '\u{E767}')];

/// Whether the screens' panel moves every screen together.
fn screens_linked() -> bool {
    APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.settings.screens_linked)).unwrap_or(false))
}

fn toggle_screens_linked() {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.settings.screens_linked = !app.settings.screens_linked;
            settings::save(&app.settings);
        }
    });
}

/// Sets a setting to the same share of its range on every screen, the built-in one included for
/// brightness.
fn set_every_screen(screens: &[monitors::Monitor], feature: monitors::Feature, fraction: f32) {
    if feature == monitors::Feature::Brightness && brightness::level().is_some() {
        brightness::set_level(fraction);
    }
    for m in screens {
        let level = match feature {
            monitors::Feature::Brightness => m.brightness,
            monitors::Feature::Contrast => m.contrast,
            _ => None,
        };
        if let Some(level) = level {
            monitors::set(&m.key, feature, (fraction * level.max as f32).round() as u32);
        }
    }
}

/// The screens' panel: the built-in screen's brightness, the night light and its strength, then
/// each external screen's brightness, contrast, volume and input over DDC/CI.
fn display_menu(hwnd: HWND) {
    // The screens as last shown: the sliders' and inputs' numbers point into it.
    let shown = std::cell::RefCell::new(Vec::<monitors::Monitor>::new());
    let mut build = |page: usize| -> panel::Page {
        let (screens, looked) = monitors::current();
        *shown.borrow_mut() = screens.clone();
        if page >= PAGE_DISPLAY_INPUTS {
            let i = page - PAGE_DISPLAY_INPUTS;
            let Some(m) = screens.get(i) else { return panel::Page { title: Some("Entrée".to_string()), rows: Vec::new() } };
            let mut rows = vec![panel::Row::Note("L'écran passe sur l'entrée choisie".to_string())];
            if let Some((current, inputs)) = &m.input {
                rows.extend(inputs.iter().enumerate().map(|(k, code)| panel::Row::Action {
                    id: DISPLAY_INPUT + i * 32 + k,
                    glyph: Some(if code == current { '\u{E73E}' } else { '\u{E8AB}' }),
                    text: monitors::input_name(*code),
                }));
            }
            return panel::Page { title: Some(m.name.clone()), rows };
        }
        let mut rows = Vec::new();
        let internal = brightness::level();
        let adjustable = screens.iter().filter(|m| m.brightness.is_some() || m.contrast.is_some()).count() + internal.is_some() as usize;
        // Linked: one brightness slider stands for every screen.
        let linked = adjustable >= 2 && screens_linked();
        if adjustable >= 2 {
            rows.push(panel::Row::Toggle { id: DISPLAY_LINK, glyph: Some('\u{E71B}'), text: "Régler tous les écrans ensemble".to_string(), on: linked });
        }
        if linked {
            rows.push(panel::Row::Section("Tous les écrans".to_string()));
            let brightness = internal.or_else(|| screens.iter().find_map(|m| m.brightness.map(|l| l.fraction())));
            if let Some(level) = brightness {
                rows.push(panel::Row::Slider { id: DISPLAY_BRIGHTNESS, glyph: Some('\u{E706}'), value: level, range: None, label: None });
            }
        } else if let Some(level) = internal {
            rows.push(panel::Row::Section("Écran intégré".to_string()));
            rows.push(panel::Row::Slider { id: DISPLAY_BRIGHTNESS, glyph: Some('\u{E706}'), value: level, range: None, label: None });
        }
        for (i, m) in screens.iter().enumerate() {
            // Linked, a screen keeps what is its own: its contrast, volume and input.
            if linked && m.contrast.is_none() && m.volume.is_none() && m.input.is_none() {
                continue;
            }
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Section(m.name.clone()));
            for (k, (feature, glyph)) in SCREEN_SLIDERS.iter().enumerate() {
                let level = match feature {
                    monitors::Feature::Brightness if linked => None,
                    monitors::Feature::Brightness => m.brightness,
                    monitors::Feature::Contrast => m.contrast,
                    _ => m.volume,
                };
                if let Some(level) = level {
                    rows.push(panel::Row::Slider { id: DISPLAY_SCREEN + i * 8 + k, glyph: Some(*glyph), value: level.fraction(), range: None, label: None });
                }
            }
            if let Some((current, _)) = &m.input {
                rows.push(panel::Row::Page { page: PAGE_DISPLAY_INPUTS + i, glyph: Some('\u{E8AB}'), text: format!("Entrée : {}", monitors::input_name(*current)) });
            }
        }
        if !looked {
            rows.push(panel::Row::Note("Recherche des écrans externes…".to_string()));
        }
        // The night light, below the screens' own settings.
        if let Some(on) = nightlight::is_on() {
            if !rows.is_empty() {
                rows.push(panel::Row::Separator);
            }
            rows.push(panel::Row::Toggle { id: DISPLAY_NIGHT, glyph: Some('\u{E708}'), text: "Éclairage nocturne".to_string(), on });
            if let Some(strength) = nightlight::strength() {
                rows.push(panel::Row::Slider { id: DISPLAY_NIGHT_STRENGTH, glyph: Some('\u{E9CA}'), value: strength, range: None, label: None });
            }
        }
        rows.push(panel::Row::Separator);
        rows.push(panel::Row::Command { id: DISPLAY_NIGHT_SETTINGS, glyph: Some('\u{E708}'), text: "Paramètres de l'éclairage nocturne".to_string(), detail: None });
        rows.push(panel::Row::Command { id: DISPLAY_SETTINGS, glyph: Some('\u{E713}'), text: "Paramètres d'affichage".to_string(), detail: None });
        panel::Page { title: None, rows }
    };
    let mut toggle = |id: usize| match id {
        DISPLAY_LINK => toggle_screens_linked(),
        DISPLAY_BRIGHTNESS if screens_linked() => set_every_screen(&shown.borrow(), monitors::Feature::Brightness, panel::slid()),
        DISPLAY_BRIGHTNESS => brightness::set_level(panel::slid()),
        DISPLAY_NIGHT => nightlight::set_on(!nightlight::is_on().unwrap_or(false)),
        DISPLAY_NIGHT_STRENGTH => nightlight::set_strength(panel::slid()),
        DISPLAY_INPUT.. => {
            let (i, k) = ((id - DISPLAY_INPUT) / 32, (id - DISPLAY_INPUT) % 32);
            if let Some(m) = shown.borrow().get(i)
                && let Some((_, inputs)) = &m.input
                && let Some(code) = inputs.get(k)
            {
                monitors::set(&m.key, monitors::Feature::Input, *code);
            }
        }
        DISPLAY_SCREEN.. => {
            let (i, k) = ((id - DISPLAY_SCREEN) / 8, (id - DISPLAY_SCREEN) % 8);
            if let Some(m) = shown.borrow().get(i)
                && let Some((feature, _)) = SCREEN_SLIDERS.get(k)
            {
                let level = match feature {
                    monitors::Feature::Brightness => m.brightness,
                    monitors::Feature::Contrast => m.contrast,
                    _ => m.volume,
                };
                let together = screens_linked() && *feature == monitors::Feature::Brightness;
                if together {
                    set_every_screen(&shown.borrow(), *feature, panel::slid());
                } else if let Some(level) = level {
                    monitors::set(&m.key, *feature, (panel::slid() * level.max as f32).round() as u32);
                }
            }
        }
        _ => {}
    };
    match bar_panel(hwnd, bar::Item::Display, &mut build, &mut toggle) {
        DISPLAY_NIGHT_SETTINGS => launch("ms-settings:nightlight"),
        DISPLAY_SETTINGS => launch("ms-settings:display"),
        _ => {}
    }
}

const DEVICES_SETTINGS: usize = 301;
const DEVICES_STORAGE: usize = 302;
/// A device asleep: this plus its index (opens the Bluetooth settings).
const DEVICES_ASLEEP: usize = 310;
/// A disk: this plus its index (opens the storage settings).
const DEVICES_DISK: usize = 350;
const PAGE_DISKS: usize = 1;

/// "27 nov., 20:43": a time (Unix milliseconds) in the PC's time zone.
fn local_date(ms: u64) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = ms * 10_000 + 116_444_736_000_000_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            return String::new();
        }
    }
    const MONTHS: [&str; 12] = ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
    let month = MONTHS.get(local.wMonth.saturating_sub(1) as usize).unwrap_or(&"");
    format!("{} {month}, {}:{:02}", local.wDay, local.wHour, local.wMinute)
}

/// The wireless devices: those connected as large tiles with their battery level, those seen
/// before and gone as "asleep" with their last level, then the disks and Windows' Bluetooth
/// settings.
fn devices_menu(hwnd: HWND) {
    let mut build = |page: usize| -> panel::Page {
        if page == PAGE_DISKS {
            let (disks, drives) = disks::read();
            let mut rows = Vec::new();
            for (i, d) in disks.iter().enumerate() {
                let health = match d.health {
                    Some(disks::Health::Good) => "Bon état",
                    Some(disks::Health::Warning) => "À surveiller",
                    Some(disks::Health::Bad) => "Défaillant",
                    None => "État inconnu",
                };
                let place = if d.external { "externe" } else { "interne" };
                let kind = if d.kind.is_empty() { String::new() } else { format!("{} · ", d.kind) };
                rows.push(panel::Row::Message {
                    id: DEVICES_DISK + i,
                    title: d.name.clone(),
                    body: format!("{kind}{} · {place}", disks::size_text(d.size)),
                    time: health.to_string(),
                });
            }
            if !drives.is_empty() {
                rows.push(panel::Row::Separator);
                rows.push(panel::Row::Section("Lecteurs".to_string()));
            }
            for d in &drives {
                let used = 1.0 - d.free as f32 / d.total.max(1) as f32;
                rows.push(panel::Row::Meter {
                    label: if d.label.is_empty() { d.letter.clone() } else { format!("{} {}", d.letter, d.label) },
                    value: format!("{} libres", disks::size_text(d.free)),
                    fraction: used,
                    colour: load_colour((used * 100.0) as u32),
                    detail: Some(format!("sur {}", disks::size_text(d.total))),
                });
            }
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Command { id: DEVICES_STORAGE, glyph: Some('\u{E713}'), text: "Paramètres de stockage".to_string(), detail: None });
            return panel::Page { title: Some("Disques".to_string()), rows };
        }
        let found = devices::latest();
        let mut rows = vec![panel::Row::Section(format!("Actifs  {}", found.len()))];
        for two in found.chunks(2) {
            rows.push(panel::Row::Tiles(
                two.iter()
                    .map(|d| panel::Tile {
                        glyph: d.glyph,
                        value: format!("{} %", d.percent),
                        name: d.name.clone(),
                        state: match d.percent {
                            100.. => "Complètement chargée",
                            0..20 => "Batterie faible",
                            _ => "Connecté",
                        }
                        .to_string(),
                        colour: panel::charge_colour(d.percent as f32),
                    })
                    .collect(),
            ));
        }
        if found.is_empty() {
            rows.push(panel::Row::Note("Aucun appareil sans fil ne donne son niveau de batterie".to_string()));
        }
        // Those seen before and gone: their last level and when.
        let asleep = devices::asleep();
        if !asleep.is_empty() {
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Section(format!("En veille  {}", asleep.len())));
            rows.extend(asleep.iter().take(6).enumerate().map(|(i, s)| panel::Row::Message {
                id: DEVICES_ASLEEP + i,
                title: s.name.clone(),
                body: format!("Dernière détection {}", local_date(s.seen)),
                time: format!("{} %", s.percent),
            }));
        }
        // The disks, in one line: how many, and whether all are well.
        let (disks, _) = disks::read();
        rows.push(panel::Row::Separator);
        if !disks.is_empty() {
            let well = disks.iter().all(|d| d.health == Some(disks::Health::Good));
            let state = if well { "en bon état" } else { "à vérifier" };
            let count = if disks.len() == 1 { "1 disque".to_string() } else { format!("{} disques", disks.len()) };
            rows.push(panel::Row::Page { page: PAGE_DISKS, glyph: Some('\u{EDA2}'), text: format!("Disques · {count}, {state}") });
        }
        rows.push(panel::Row::Command {
            id: DEVICES_SETTINGS,
            glyph: Some('\u{E702}'),
            text: "Paramètres Bluetooth et appareils".to_string(),
            detail: None,
        });
        panel::Page { title: None, rows }
    };
    match bar_panel(hwnd, bar::Item::Devices, &mut build, &mut |_| {}) {
        DEVICES_SETTINGS => launch("ms-settings:bluetooth"),
        DEVICES_STORAGE => launch("ms-settings:storagesense"),
        id if (DEVICES_ASLEEP..DEVICES_DISK).contains(&id) => launch("ms-settings:bluetooth"),
        id if id >= DEVICES_DISK => launch("ms-settings:disksandvolumes"),
        _ => {}
    }
}

const APP_NEW_WINDOW: usize = 201;
const APP_MINIMIZE: usize = 202;
const APP_MINIMIZE_OTHERS: usize = 203;
const APP_QUIT: usize = 204;
const APP_MAXIMIZE: usize = 205;
/// Places the window on a part of its screen: this plus the part's index in `layout::ZONES`.
const APP_ZONE: usize = 220;
const PAGE_LAYOUT: usize = 1;

/// The application in front's panel: its windows, a new window, minimize it or the others, quit it.
fn app_menu(hwnd: HWND) {
    let front = APP.with(|app| {
        let app = app.try_borrow().ok()?;
        let app = app.as_ref()?;
        match bars::find(app, hwnd) {
            Some(i) => {
                let extra = &app.extra_bars[i];
                let (key, item) = extra.front.clone()?;
                Some((key, item, extra.status.app.clone(), extra.front_window))
            }
            None => {
                let (key, item) = app.front_app.clone()?;
                // A bar of its own on each screen: the window in front on the main bar's screen.
                let window = match bars::Mode::of(&app.settings.bar_screens) {
                    bars::Mode::Each => running::front_window_on(bars::main_screen(&app.settings).monitor).unwrap_or_default(),
                    _ => running::foreground(),
                };
                Some((key, item, app.bar_status.app.clone(), window))
            }
        }
    });
    // The window in front, the one the layout commands move.
    let Some((key, item, name, window)) = front else { return };
    let mut build = |page: usize| -> panel::Page {
        let command = |id: usize, glyph: char, text: String| panel::Row::Command { id, glyph: Some(glyph), text, detail: None };
        if page == PAGE_LAYOUT {
            let mut rows = vec![command(APP_MAXIMIZE, '\u{E740}', "Plein écran".to_string())];
            for (i, (_, text, glyph)) in layout::ZONES.iter().enumerate() {
                // A line between halves, quarters, thirds and the middle.
                if [2, 4, 8, 11].contains(&i) {
                    rows.push(panel::Row::Separator);
                }
                rows.push(command(APP_ZONE + i, *glyph, text.to_string()));
            }
            return panel::Page { title: Some("Disposer la fenêtre".to_string()), rows };
        }
        let mut rows = vec![panel::Row::Section(name.clone())];
        rows.extend(window_rows(&key));
        if !window.is_invalid() {
            rows.push(panel::Row::Page { page: PAGE_LAYOUT, glyph: Some('\u{E737}'), text: "Disposer la fenêtre".to_string() });
        }
        rows.extend([
            command(APP_NEW_WINDOW, '\u{E710}', "Nouvelle fenêtre".to_string()),
            command(APP_MINIMIZE, '\u{E921}', format!("Réduire {name}")),
            command(APP_MINIMIZE_OTHERS, '\u{E7C4}', "Réduire les autres apps".to_string()),
            panel::Row::Separator,
            command(APP_QUIT, '\u{E711}', format!("Quitter {name}")),
        ]);
        panel::Page { title: None, rows }
    };
    match bar_panel(hwnd, bar::Item::App, &mut build, &mut |_| {}) {
        APP_NEW_WINDOW => launch(&item),
        APP_MINIMIZE => {
            for window in running::windows_of(&key) {
                unsafe {
                    let _ = ShowWindow(window, SW_MINIMIZE);
                }
            }
        }
        APP_MINIMIZE_OTHERS => running::minimize_all_but(&key),
        APP_MAXIMIZE => layout::maximize(window),
        id if (APP_ZONE..APP_ZONE + layout::ZONES.len()).contains(&id) => {
            layout::place(window, layout::ZONES[id - APP_ZONE].0);
            running::bring_to_front(window);
        }
        APP_QUIT => {
            for window in running::windows_of(&key) {
                unsafe {
                    let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        id if id >= CMD_WINDOW => pick_window(&key, id),
        _ => {}
    }
}

/// Runs `file` with `parameters`.
fn run(file: &str, parameters: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(file), &HSTRING::from(parameters), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Whether `hwnd` is a bar: the main one or another screen's.
fn is_bar(hwnd: HWND) -> bool {
    APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.surfaces[BAR].hwnd == hwnd || bars::find(a, hwnd).is_some())).unwrap_or(false))
}

/// Whether `hwnd` is the main bar, the one that moves, stretches and reorders.
fn is_main_bar(hwnd: HWND) -> bool {
    APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.surfaces[BAR].hwnd == hwnd)).unwrap_or(false))
}

fn hide_tooltip(app: &App) {
    unsafe {
        let _ = ShowWindow(app.tip.surface.hwnd, SW_HIDE);
        let _ = ShowWindow(app.tip.surface.shadow.hwnd, SW_HIDE);
    }
}

/// Over a dock icon or a bar item, the window takes the mouse itself (wave, hover, click);
/// elsewhere the plate drags.
fn hit_test(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
    let over_icon = APP.with(|app| {
        let Ok(app) = app.try_borrow() else { return false };
        let Some(app) = app.as_ref() else { return false };
        let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
        if hwnd == app.surfaces[BAR].hwnd {
            // The floating bar's ends are its own too: dragging them stretches it.
            let edge = (BAR_EDGE * app.scale).round() as i32;
            let mut rect = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut rect) };
            let end = !app.settings.bar_full_width && (pt.x < edge || rect.right - pt.x <= edge);
            return end || bar_item_at(app, hwnd, pt.x as f32).is_some();
        }
        // Another screen's bar stays where it is: all of it takes the mouse.
        if bars::find(app, hwnd).is_some() {
            return true;
        }
        if hwnd != app.surfaces[DOCK].hwnd {
            return false;
        }
        // The desktop's bar too: elsewhere a click would start dragging the dock, which stays
        // in its place when anchored.
        icon_at(app, pt.x as f32).is_some() || on_desktop_bar(app, pt.x as f32) || app.settings.dock_anchored
    });
    LRESULT(if over_icon { HTCLIENT } else { HTCAPTION } as isize)
}

/// The wave follows the pointer; the tooltip names the icon under it and rides above it.
fn on_mouse_move(hwnd: HWND, lparam: LPARAM) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let track = APP.with(|app| -> Result<bool> {
        let Ok(mut app) = app.try_borrow_mut() else { return Ok(false) };
        let Some(app) = app.as_mut() else { return Ok(false) };
        let track = !app.tracking_leave;
        app.tracking_leave = true;
        // Past the icons the plate's right end stays put while the wave is up, so the bar is
        // found in the same place whether the icons are magnified or not.
        let on_bar = on_desktop_bar(app, x);
        let hovered = if on_bar { None } else { icon_at(app, x) };
        let now = Instant::now();
        // Entering: the wave rises; then it follows the pointer, which the compositor reads.
        if app.wave_since.is_none() {
            app.wave_since = Some(now);
            set_dock_region(app, true);
        }
        // On the desktop's bar no icon grows: the wave settles until the pointer comes back.
        if on_bar {
            layout_dock(app, None, SETTLE_MS)?;
        } else {
            layout_dock(app, Some(x), RISE_MS)?;
        }
        let changed = hovered != app.hovered;
        app.hovered = hovered;
        let _ = app.desktop_bar.SetOpacity(if app.geometry.tail == 0.0 { 0.0 } else if on_bar { DESKTOP_BAR_HOVER } else { DESKTOP_BAR_REST });
        let was_bar = DESKTOP_TIP.swap(on_bar, std::sync::atomic::Ordering::Relaxed);
        match hovered {
            // An icon's menu is open over the dock: the name would sit on top of it.
            _ if DOCK_MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) => hide_tooltip(app),
            None if on_bar => {
                let fresh = !was_bar || !unsafe { IsWindowVisible(app.tip.surface.hwnd) }.as_bool();
                if fresh {
                    render_tooltip_text(app, "Afficher le bureau")?;
                }
                let (left, plate_y, width, _) = app.surfaces[DOCK].plate.get();
                let g = &app.geometry;
                place_tooltip_at(app, left + width - (g.pad + g.tail) / 2.0, plate_y + g.pad, fresh)?;
            }
            // The windows' previews stand in for the name.
            Some(_) if app.preview.icon.is_some() => hide_tooltip(app),
            // Just clicked: no name until the pointer has left the icon.
            Some(i) if app.preview.quiet == Some(i) => hide_tooltip(app),
            Some(i) => {
                let fresh = changed || was_bar || !unsafe { IsWindowVisible(app.tip.surface.hwnd) }.as_bool();
                if fresh {
                    render_tooltip(app, i)?;
                }
                place_tooltip(app, i, fresh)?;
            }
            None if changed || was_bar => hide_tooltip(app),
            None => {}
        }
        Ok(track)
    });
    if track.unwrap_or(false) {
        let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
        let _ = unsafe { TrackMouseEvent(&mut tme) };
    }
}

/// The wave settles; the region and shadow shrink back once it has (see `SETTLE_TIMER`).
fn on_mouse_leave(hwnd: HWND) {
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        app.tracking_leave = false;
        app.hovered = None;
        if app.geometry.tail > 0.0 {
            let _ = app.desktop_bar.SetOpacity(DESKTOP_BAR_REST);
        }
        if DESKTOP_TIP.swap(false, std::sync::atomic::Ordering::Relaxed) {
            hide_tooltip(app);
        }
        if app.wave_since.take().is_none() {
            return;
        }
        hide_tooltip(app);
        let _ = layout_dock(app, None, SETTLE_MS);
    });
    unsafe { SetTimer(Some(hwnd), SETTLE_TIMER, SETTLE_MS as u32 + 20, None) };
}

/// Automatic hiding, checked every `AUTOHIDE_POLL_MS`: a shown dock slides away once the pointer
/// has been off it for the delay chosen (`Settings::dock_hide_delay`; never while its menu is open or its wave is up); a hidden
/// dock comes back when the pointer reaches the screen's bottom edge below it.
fn on_autohide_tick() {
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        let dock_hwnd = app.surfaces[DOCK].hwnd;
        // Turned off, the dock leaves and stays away.
        if !app.settings.dock_enabled {
            if !app.surfaces[DOCK].hidden.get() {
                let _ = hide_dock(app);
            }
            return;
        }
        if fullscreen::on(dock_hwnd) {
            if !app.surfaces[DOCK].hidden.get() {
                app.dock_fullscreen = true;
                let _ = hide_dock(app);
            }
            return;
        }
        // Anchored, the dock keeps its place shown, as Windows' taskbar does.
        let hides = app.autohide && !app.settings.dock_anchored;
        if std::mem::take(&mut app.dock_fullscreen) && !hides {
            let _ = show_dock(app);
        }
        if !hides {
            return;
        }
        let mut pointer = POINT::default();
        if unsafe { GetCursorPos(&mut pointer) }.is_err() {
            return;
        }
        let dock = &app.surfaces[DOCK];
        let Some((x, y, w, h)) = dock.plate_on_screen() else { return };
        let now = Instant::now();
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let found = unsafe { GetMonitorInfoW(MonitorFromWindow(dock.hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor) }.as_bool();

        if dock.hidden.get() {
            if found && pointer.y >= monitor.rcMonitor.bottom - REVEAL_EDGE && pointer.x >= x && pointer.x < x + w {
                app.pointer_seen = now;
                let _ = show_dock(app);
            }
            return;
        }

        // On the dock: its plate, a margin around it, and the band above where magnified icons rise.
        let mut window = RECT::default();
        let _ = unsafe { GetWindowRect(dock.hwnd, &mut window) };
        // A dock on the screen's bottom edge also owns the strip under it down to that edge, where
        // the pointer that brought it back rests: otherwise it would hide and show again in turn.
        let mut bottom = y + h + AUTOHIDE_MARGIN;
        if found && monitor.rcMonitor.bottom - window.bottom <= (60.0 * app.scale).round() as i32 {
            bottom = bottom.max(monitor.rcMonitor.bottom);
        }
        let near = pointer.x >= x - AUTOHIDE_MARGIN
            && pointer.x < x + w + AUTOHIDE_MARGIN
            && pointer.y >= window.top - AUTOHIDE_MARGIN
            && pointer.y < bottom;
        // A click elsewhere (a button held now, or another window brought to the front) hides the
        // dock at once, its wave too: the user has moved on to a window.
        let pressed = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } as u16 & 0x8000 != 0);
        let front = running::foreground().0 as isize;
        let switched = LAST_FRONT.replace(front) != front;
        if !near && (pressed || switched) && !MENU_OPEN.get() && app.preview.icon.is_none() && !dock_held() {
            if app.wave_since.take().is_some() {
                app.hovered = None;
                app.tracking_leave = false;
                let _ = layout_dock(app, None, 0);
                set_dock_region(app, false);
            }
            let _ = hide_dock(app);
            return;
        }
        if near || MENU_OPEN.get() || app.wave_since.is_some() || app.preview.icon.is_some() {
            app.pointer_seen = now;
        } else if now.checked_duration_since(app.pointer_seen).is_some_and(|away| away.as_millis() > app.settings.dock_hide_delay.min(settings::HIDE_DELAY_MAX) as u128) {
            let _ = hide_dock(app);
        }
    });
}

/// Slides the dock down out of sight and fades it and its shadow; its windows are hidden once
/// the slide is over (`HIDDEN_TIMER`), so nothing of it takes the mouse.
fn hide_dock(app: &App) -> Result<()> {
    let dock = &app.surfaces[DOCK];
    if dock.hidden.replace(true) {
        return Ok(());
    }
    hide_tooltip(app);
    let root: CompositionObject = dock.root.cast()?;
    let drop = app.geometry.plate_h + app.geometry.icon / 2.0;
    animate_v3(&app.compositor, &root, "Offset", Vector3 { X: 0.0, Y: drop, Z: 0.0 }, SLIDE_MS)?;
    animate_scalar(&app.compositor, &root, "Opacity", 0.0, SLIDE_MS)?;
    animate_scalar(&app.compositor, &dock.shadow.root.cast()?, "Opacity", 0.0, SLIDE_MS)?;
    unsafe { SetTimer(Some(dock.hwnd), HIDDEN_TIMER, SLIDE_MS as u32 + 30, None) };
    Ok(())
}

fn on_hidden(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), HIDDEN_TIMER);
    }
    APP.with(|app| {
        let Ok(app) = app.try_borrow() else { return };
        let Some(app) = app.as_ref() else { return };
        // The dock or a bar; the pointer may have brought it back during the slide.
        let surface = app.surfaces.iter().chain(app.extra_bars.iter().map(|b| &b.surface)).find(|s| s.hwnd == hwnd);
        if let Some(surface) = surface
            && surface.hidden.get()
        {
            hide_windows(surface);
        }
    });
}

/// Hides a surface's window and its shadow's.
fn hide_windows(surface: &Surface) {
    unsafe {
        let _ = ShowWindow(surface.hwnd, SW_HIDE);
        let _ = ShowWindow(surface.shadow.hwnd, SW_HIDE);
    }
}

/// Whether the main bar is being stretched, or an item on it held or moved: it stays shown.
fn bar_busy() -> bool {
    BAR_HOLD.get().is_some() || BAR_STRETCH.get().is_some()
}

/// Shows the dock's windows again, above other topmost windows, and slides it back up.
fn show_dock(app: &App) -> Result<()> {
    let dock = &app.surfaces[DOCK];
    // Turned off, it stays out of sight.
    if !app.settings.dock_enabled || !dock.hidden.replace(false) {
        return Ok(());
    }
    unsafe {
        let _ = KillTimer(Some(dock.hwnd), HIDDEN_TIMER);
        // The shadow first: it owns the dock, which then stays above it.
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        SetWindowPos(dock.shadow.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags)?;
        SetWindowPos(dock.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags)?;
    }
    dock.sync_shadow()?;
    let root: CompositionObject = dock.root.cast()?;
    animate_v3(&app.compositor, &root, "Offset", Vector3 { X: 0.0, Y: 0.0, Z: 0.0 }, SLIDE_MS)?;
    animate_scalar(&app.compositor, &root, "Opacity", 1.0, SLIDE_MS)?;
    animate_scalar(&app.compositor, &dock.shadow.root.cast()?, "Opacity", 1.0, SLIDE_MS)
}

/// How long an application's request for attention keeps bouncing its icon.
const ATTENTION_MAX: Duration = Duration::from_secs(30);
/// The pause between two bounces of an icon.
const ATTENTION_EVERY: Duration = Duration::from_secs(5);
/// How long the dock stays up after rising for an application that asks for attention.
const ATTENTION_REVEAL: Duration = Duration::from_secs(3);

/// Shell event: a window asks for attention (the crate does not define it).
const HSHELL_FLASH: u32 = 0x8006;
/// Shell event: an application is brought to the front (the crate does not define it).
const HSHELL_RUDEAPPACTIVATED: u32 = 0x8004;

/// What to do with an icon whose application asked for attention.
#[derive(Debug, PartialEq)]
enum Step {
    /// Stop: the application is in front, or the request is too old.
    Clear,
    /// Bounce the icon again.
    Bounce,
    /// Nothing yet.
    Wait,
}

/// Decides the next step from the time since the request and since the last bounce.
fn attention_step(since: Duration, last: Duration, in_front: bool) -> Step {
    if in_front || since > ATTENTION_MAX {
        Step::Clear
    } else if last > ATTENTION_EVERY {
        Step::Bounce
    } else {
        Step::Wait
    }
}

/// Reacts to a shell event: an application that flashes starts bouncing on the dock, and one that
/// comes to the front stops.
fn on_shell_event(code: u32, hwnd: HWND) {
    if code != HSHELL_FLASH && code != HSHELL_WINDOWACTIVATED && code != HSHELL_RUDEAPPACTIVATED {
        return;
    }
    let Some((key, _)) = running::app_of(hwnd) else { return };
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            let Some(i) = app.icons.iter().position(|icon| icon.key == key) else { return };
            if code == HSHELL_FLASH {
                if app.icons[i].attention.is_some() {
                    return;
                }
                let now = Instant::now();
                app.icons[i].attention = Some((now, now));
                bounce(&app.compositor, &app.icons[i], app.geometry.icon * 0.5);
                // A game in full screen must not see the dock rise.
                if !fullscreen::on(app.surfaces[DOCK].hwnd) {
                    let _ = show_dock(app);
                    app.pointer_seen = Instant::now() + ATTENTION_REVEAL;
                }
            } else {
                app.icons[i].attention = None;
            }
        }
    });
}

/// Bounces again the icons that are still asking for attention, and stops those that no longer do.
fn attention_tick(app: &mut App) {
    let front = running::app_of(running::foreground()).map(|(key, _)| key);
    let height = app.geometry.icon * 0.5;
    for i in 0..app.icons.len() {
        let Some((since, last)) = app.icons[i].attention else { continue };
        let in_front = front.as_deref() == Some(app.icons[i].key.as_str());
        match attention_step(since.elapsed(), last.elapsed(), in_front) {
            Step::Clear => app.icons[i].attention = None,
            Step::Bounce => {
                app.icons[i].attention = Some((since, Instant::now()));
                bounce(&app.compositor, &app.icons[i], height);
            }
            Step::Wait => {}
        }
    }
}

/// Lifts an icon by `height` pixels and lets it fall twice, smaller the second time. It moves the
/// visual's `Translation`, which adds to the `Offset` the magnifying wave drives.
fn bounce(compositor: &Compositor, icon: &DockIcon, height: f32) {
    let _ = (|| -> Result<()> {
        let visual: Visual = icon.visual.cast()?;
        visual.Properties()?.InsertVector3(&HSTRING::from("Translation"), Vector3::default())?;
        let animation = compositor.CreateVector3KeyFrameAnimation()?;
        let at = |y: f32| Vector3 { X: 0.0, Y: y, Z: 0.0 };
        animation.InsertKeyFrame(0.0, at(0.0))?;
        animation.InsertKeyFrame(0.25, at(-height))?;
        animation.InsertKeyFrame(0.5, at(0.0))?;
        animation.InsertKeyFrame(0.75, at(-0.5 * height))?;
        animation.InsertKeyFrame(1.0, at(0.0))?;
        animation.SetDuration(TimeSpan { Duration: 700 * 10_000 })?;
        visual.StartAnimation(&HSTRING::from("Translation"), &animation)
    })();
}

fn on_settled(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), SETTLE_TIMER);
    }
    APP.with(|app| {
        let Ok(app) = app.try_borrow() else { return };
        let Some(app) = app.as_ref() else { return };
        // The pointer may have come back meanwhile: then the wave is up again and keeps its region.
        if app.wave_since.is_none() {
            set_dock_region(app, false);
            let _ = app.surfaces[DOCK].sync_shadow();
        }
    });
}

/// An icon pressed on the dock: where the press started, the icon's path, and whether it has
/// moved far enough to be dragged (then the release reorders rather than clicks).
struct DockDrag {
    start_x: f32,
    path: String,
    moving: bool,
}

thread_local! {
    static DOCK_DRAG: RefCell<Option<DockDrag>> = const { RefCell::new(None) };
}

/// How far, in pixels at 100 %, a pressed icon must move before it is dragged.
const DOCK_DRAG_START: f32 = 6.0;
/// How faint the dragged icon shows while it is carried.
const DOCK_DRAG_OPACITY: f32 = 0.6;

/// A press on a dock icon: it may become a click or a drag (see `drag_dock_icon`).
fn press_dock(hwnd: HWND, lparam: LPARAM) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let path = APP.with(|app| {
        let app = app.try_borrow().ok()?;
        let app = app.as_ref()?;
        if hwnd != app.surfaces[DOCK].hwnd || on_desktop_bar(app, x) {
            return None;
        }
        icon_at(app, x).map(|i| app.icons[i].path.clone())
    });
    // The clock stays at the dock's end.
    let Some(path) = path.filter(|p| p != clock::ITEM) else { return };
    DOCK_DRAG.with(|d| *d.borrow_mut() = Some(DockDrag { start_x: x, path, moving: false }));
    unsafe { SetCapture(hwnd) };
}

/// Whether a dock icon is held (pressed, dragged or not).
fn dock_held() -> bool {
    DOCK_DRAG.with(|d| d.borrow().is_some())
}

/// The pointer moves with an icon held: past `DOCK_DRAG_START` the icon is carried, and the dock's
/// order changes as it passes the other icons. Pinned icons move among the pinned, open ones among
/// the open; an open icon carried among the pinned becomes pinned there. Returns whether it is
/// being carried.
fn drag_dock_icon(lparam: LPARAM) -> bool {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let Some(path) = DOCK_DRAG.with(|d| {
        let mut d = d.borrow_mut();
        let drag = d.as_mut()?;
        let threshold = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| DOCK_DRAG_START * a.scale))).unwrap_or(DOCK_DRAG_START);
        if !drag.moving && (x - drag.start_x).abs() < threshold {
            return None;
        }
        drag.moving = true;
        Some(drag.path.clone())
    }) else {
        return false;
    };
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        hide_tooltip(app);
        preview::hide(app);
        let Some(from) = app.icons.iter().position(|icon| icon.path == path) else { return };
        // Past either end, the end icon's place.
        let g = &app.geometry;
        let last = app.icons.len().saturating_sub(1);
        let to = icon_at(app, x).unwrap_or(if app.icons.is_empty() || x < g.rest_centre(0) { 0 } else { last });
        let mut changed = false;
        if to != from {
            let (target, target_pinned, pinned) = (app.icons[to].path.clone(), app.icons[to].pinned, app.icons[from].pinned);
            let same = |p: &String, q: &String| p.eq_ignore_ascii_case(q);
            match (pinned, target_pinned) {
                (true, true) | (false, false) => {
                    let list = if pinned { &mut app.pinned } else { &mut app.unpinned };
                    if let (Some(a), Some(b)) = (list.iter().position(|p| same(p, &path)), list.iter().position(|p| same(p, &target))) {
                        let item = list.remove(a);
                        list.insert(b, item);
                        changed = true;
                    }
                }
                (false, true) => {
                    if let Some(b) = app.pinned.iter().position(|p| same(p, &target)) {
                        app.unpinned.retain(|p| !same(p, &path));
                        app.pinned.insert(b, path.clone());
                        changed = true;
                    }
                }
                // A pinned icon stays among the pinned: its menu unpins it.
                (true, false) => {}
            }
        }
        if changed {
            if let Err(e) = rebuild_dock(app) {
                eprintln!("dock: {e}");
            }
            update_dots(app, &running::open_apps(), false);
            update_badges(app);
            set_dock_region(app, true);
        }
        let _ = layout_dock(app, Some(x), 0);
        if let Some(icon) = app.icons.iter().find(|icon| icon.path == path) {
            let _ = icon.visual.SetOpacity(DOCK_DRAG_OPACITY);
        }
    });
    true
}

/// The held icon is let go: a drag keeps the new order (returns true); a press that did not move
/// is a click (returns false). A pointer let go off the dock then lets the wave settle.
fn release_dock_icon(hwnd: HWND) -> bool {
    let Some(drag) = DOCK_DRAG.with(|d| d.borrow_mut().take()) else { return false };
    let _ = unsafe { ReleaseCapture() };
    if !drag.moving {
        return false;
    }
    APP.with(|app| {
        let Ok(mut app) = app.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        if let Some(icon) = app.icons.iter().find(|icon| icon.path == drag.path) {
            let _ = icon.visual.SetOpacity(1.0);
        }
        // A failure only means the order is not kept for the next run.
        let _ = apps::save_pinned(&app.pinned);
        app.tracking_leave = true;
    });
    // Watched again: off the dock, the leave comes at once.
    let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
    let _ = unsafe { TrackMouseEvent(&mut tme) };
    true
}

/// A click on a dock icon: an application with an open window comes to the front (its front-most
/// window, restored if minimized), or goes down to the taskbar if it already is in front;
/// an application without one is launched.
fn on_click(lparam: LPARAM) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    // The bar at the dock's end: the desktop, or the windows back, as Windows + D does.
    if APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| on_desktop_bar(a, x)))).unwrap_or(false) {
        press_with_windows_key(VK_D);
        return;
    }
    let picked = APP.with(|app| {
        let app = app.try_borrow().ok()?;
        let app = app.as_ref()?;
        let icon = &app.icons[icon_at(app, x)?];
        let dock = app.surfaces[DOCK].hwnd;
        let mut rect = RECT::default();
        let above = unsafe { GetWindowRect(dock, &mut rect) }
            .ok()
            .map(|_| POINT { x: rect.left + icon.centre.round() as i32, y: rect.top + icon.top.round() as i32 - (8.0 * app.scale).round() as i32 });
        Some((icon.path.clone(), icon.key.clone(), icon.visual.clone(), app.compositor.clone(), icon.name.clone(), dock, above))
    });
    let Some((path, key, visual, compositor, name, dock, above)) = picked else { return };
    // The clock opens Windows' Clock.
    if path == clock::ITEM {
        launch(clock::OPENS);
        return;
    }

    // A pinned folder shows its newest files above its icon rather than opening.
    if let Some(at) = above
        && stack::is_folder(&path)
    {
        APP.with(|app| {
            if let Ok(app) = app.try_borrow()
                && let Some(app) = app.as_ref()
            {
                hide_tooltip(app);
            }
        });
        stack::show(dock, at, &path, &name);
        return;
    }

    let windows = running::windows_of(&key);
    if let Some(&front) = windows.first() {
        let foreground = running::foreground();
        if windows.contains(&foreground) {
            unsafe {
                let _ = ShowWindow(foreground, SW_MINIMIZE);
            }
        } else {
            running::bring_to_front(front);
        }
        return;
    }

    // A short dip, so the click is seen before the application opens.
    if let (Ok(object), Ok(animation)) = (visual.cast::<CompositionObject>(), compositor.CreateScalarKeyFrameAnimation()) {
        let _ = animation.InsertKeyFrame(0.5, 0.45);
        let _ = animation.InsertKeyFrame(1.0, 1.0);
        let _ = animation.SetDuration(TimeSpan::from(Duration::from_millis(360)));
        let _ = object.StartAnimation(&HSTRING::from("Opacity"), &animation);
    }
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
}

/// A click on a dock icon leaves the focus where it is, so the click can tell whether the
/// application is already in front; a click on the plate's edges (to drag it) activates the dock.
fn mouse_activate(lparam: LPARAM) -> LRESULT {
    let hit = (lparam.0 & 0xFFFF) as u32;
    LRESULT(if hit == HTCLIENT { MA_NOACTIVATE } else { MA_ACTIVATE } as isize)
}

/// Keeps a plate's shadow window under the plate when the plate's window moves.
fn on_move(hwnd: HWND) {
    APP.with(|app| {
        let Ok(app) = app.try_borrow() else { return };
        let Some(app) = app.as_ref() else { return };
        if let Some(s) = app.surfaces.iter().chain(app.extra_bars.iter().map(|b| &b.surface)).find(|s| s.hwnd == hwnd) {
            let _ = s.sync_shadow();
        }
    });
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => hit_test(hwnd, lparam),
        WM_WINDOWPOSCHANGING => {
            bars::keep_on_strip(hwnd, lparam);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // The floating bar's ends stretch it, as a window's edges do.
        WM_SETCURSOR if is_main_bar(hwnd) && (BAR_STRETCH.get().is_some() || on_bar_end(hwnd)) => {
            if let Ok(cursor) = unsafe { LoadCursorW(None, IDC_SIZEWE) } {
                unsafe { SetCursor(Some(cursor)) };
            }
            LRESULT(1)
        }
        WM_LBUTTONDOWN if is_main_bar(hwnd) && on_bar_end(hwnd) => {
            start_bar_stretch(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE if is_main_bar(hwnd) && BAR_STRETCH.get().is_some() => {
            stretch_bar();
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED if is_main_bar(hwnd) && BAR_STRETCH.get().is_some() => {
            end_bar_stretch(hwnd);
            LRESULT(0)
        }
        // A held press on an item of the bar's right moves its group among the others.
        WM_LBUTTONDOWN if is_bar(hwnd) => {
            press_bar(hwnd, lparam);
            LRESULT(0)
        }
        // A screen added, removed or resized: the bars take their places again.
        WM_DISPLAYCHANGE if is_main_bar(hwnd) => {
            APP.with(|app| {
                if let Ok(mut app) = app.try_borrow_mut()
                    && let Some(app) = app.as_mut()
                {
                    let full = app.settings.bar_full_width;
                    if let Err(e) = set_bar_mode(app, full) {
                        eprintln!("bar: {e}");
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == HOLD_TIMER => {
            pick_up_bar_item(hwnd);
            LRESULT(0)
        }
        WM_SETCURSOR if is_bar(hwnd) && BAR_HOLD.get().is_some_and(|h| h.moving) => {
            if let Ok(cursor) = unsafe { LoadCursorW(None, IDC_SIZEALL) } {
                unsafe { SetCursor(Some(cursor)) };
            }
            LRESULT(1)
        }
        WM_MOUSEMOVE if is_bar(hwnd) && BAR_HOLD.get().is_some_and(|h| h.moving) => {
            move_bar_item(lparam);
            LRESULT(0)
        }
        WM_LBUTTONUP if is_bar(hwnd) && BAR_HOLD.get().is_some() => {
            if release_bar(hwnd) == Some(false) {
                on_bar_click(hwnd, lparam);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED if is_bar(hwnd) && BAR_HOLD.get().is_some() => {
            let _ = release_bar(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE if is_bar(hwnd) => {
            on_bar_mouse_move(hwnd, lparam);
            LRESULT(0)
        }
        WM_MOUSELEAVE if is_bar(hwnd) => {
            on_bar_mouse_leave();
            LRESULT(0)
        }
        WM_LBUTTONUP if is_bar(hwnd) => {
            on_bar_click(hwnd, lparam);
            LRESULT(0)
        }
        APPBAR_MESSAGE => {
            on_appbar_message(wparam);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == BAR_HIDE_TIMER => {
            APP.with(|app| {
                if let Ok(app) = app.try_borrow()
                    && let Some(app) = app.as_ref()
                {
                    bars::autohide_tick(app);
                    bars::autofold_tick(app);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == FOLDED_TIMER => {
            APP.with(|app| {
                if let Ok(app) = app.try_borrow()
                    && let Some(app) = app.as_ref()
                {
                    bars::on_folded(app, hwnd);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == BAR_TIMER => {
            refresh_bar(false);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == VISUALIZER_TIMER => {
            on_visualizer_tick();
            LRESULT(0)
        }
        // A press on a dock icon: a click on release, or a drag that reorders the dock.
        WM_LBUTTONDOWN => {
            press_dock(hwnd, lparam);
            LRESULT(0)
        }
        WM_MOUSEMOVE if dock_held() && drag_dock_icon(lparam) => LRESULT(0),
        WM_LBUTTONUP if dock_held() => {
            if !release_dock_icon(hwnd) {
                preview::dismiss();
                on_click(lparam);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED if dock_held() => {
            release_dock_icon(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            on_mouse_move(hwnd, lparam);
            LRESULT(0)
        }
        // While an icon is carried the pointer may leave the dock: the wave stays until it is let go.
        WM_MOUSELEAVE if dock_held() => LRESULT(0),
        WM_MOUSELEAVE => {
            on_mouse_leave(hwnd);
            LRESULT(0)
        }
        WM_RBUTTONUP if is_bar(hwnd) => {
            on_bar_right_click(hwnd, lparam);
            LRESULT(0)
        }
        // Between its items the bar is a caption (it drags): a right click there arrives as
        // non-client, in screen coordinates.
        WM_NCRBUTTONUP if is_bar(hwnd) => {
            let mut at = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
            on_bar_right_click(hwnd, LPARAM(((at.y as u16 as isize) << 16) | at.x as u16 as isize));
            LRESULT(0)
        }
        // Off its icons the dock is a caption too (it drags): a right click there opens the logo menu.
        WM_NCRBUTTONUP if APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.surfaces[DOCK].hwnd == hwnd))).unwrap_or(false) => {
            let mut at = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
            preview::dismiss();
            logo_menu_from_dock(hwnd, at.x as f32);
            LRESULT(0)
        }
        // The wheel over the virtual desktops goes to the one before or after.
        WM_MOUSEWHEEL if is_bar(hwnd) => {
            let mut at = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
            let item = APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().and_then(|a| bar_item_at(a, hwnd, at.x as f32))));
            if matches!(item, Some(bar::Item::Desktop(_))) {
                desktops::on_wheel((wparam.0 >> 16) as u16 as i16);
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_RBUTTONUP => {
            preview::dismiss();
            on_context_menu(hwnd, lparam);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            preview::dismiss();
            on_click(lparam);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => mouse_activate(lparam),
        WM_MOVE => {
            on_move(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == RUNNING_TIMER => {
            sync_dock(false, true);
            taskbar::enforce(true);
            APP.with(|app| {
                if let Ok(mut app) = app.try_borrow_mut()
                    && let Some(app) = app.as_mut()
                {
                    follow_work_area(app);
                    attention_tick(app);
                    // The clock: its hands set on the time again now and then (a sleep, a change of
                    // time), its figures each minute.
                    if let Some(face) = app.clock.as_mut() {
                        face.tick(&app.compositor, &app.painter, false);
                    }
                }
            });
            LRESULT(0)
        }
        // The system's time changed: the clock's hands follow at once.
        WM_TIMECHANGE => {
            APP.with(|app| {
                if let Ok(mut app) = app.try_borrow_mut()
                    && let Some(app) = app.as_mut()
                    && let Some(face) = app.clock.as_mut()
                {
                    face.tick(&app.compositor, &app.painter, true);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == AUTOHIDE_TIMER => {
            fullscreen::update();
            on_autohide_tick();
            // Explorer shows its taskbar again for the Windows key: hide it before it is seen.
            taskbar::enforce(false);
            LRESULT(0)
        }
        // Explorer started again and built a new taskbar.
        m if Some(&m) == TASKBAR_CREATED.get() => {
            taskbar::enforce(true);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        m if Some(&m) == SHELL_HOOK.get() => {
            on_shell_event(wparam.0 as u32, HWND(lparam.0 as *mut _));
            LRESULT(0)
        }
        WM_CLIPBOARDUPDATE => {
            clipboard::changed();
            LRESULT(0)
        }
        // The Windows key alone (see `winkey`): the launcher stands in for the Start menu.
        winkey::WM_WIN_ALONE => {
            run_shortcut("launcher.show");
            LRESULT(0)
        }
        // A file appeared on the desktop: once it has settled, a new shortcut takes its icon.
        desktop_icons::WM_DESKTOP_CHANGED => {
            if desktop_icons::foreign_event() {
                unsafe { SetTimer(Some(hwnd), DESKTOP_TIMER, DESKTOP_SETTLE_MS, None) };
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == DESKTOP_TIMER => {
            unsafe {
                let _ = KillTimer(Some(hwnd), DESKTOP_TIMER);
            }
            sync_desktop_icons(false);
            LRESULT(0)
        }
        WM_HOTKEY => {
            if let Some(action) = shortcuts::action_of(wparam.0 as i32) {
                run_shortcut(&action);
            }
            LRESULT(0)
        }
        // The session closes: Moorlet may not reach its own end.
        WM_ENDSESSION if wparam.0 != 0 => {
            taskbar::restore_if_hidden();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == PREVIEW_TIMER => {
            APP.with(|app| {
                if let Ok(mut app) = app.try_borrow_mut()
                    && let Some(app) = app.as_mut()
                {
                    preview::tick(app);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == HIDDEN_TIMER => {
            on_hidden(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == SETTLE_TIMER => {
            on_settled(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            on_key(VIRTUAL_KEY(wparam.0 as u16));
            LRESULT(0)
        }
        WM_DROPFILES if is_bar(hwnd) => {
            let handle = HDROP(wparam.0 as *mut _);
            let files: Vec<String> = drop::files(handle);
            unsafe { DragFinish(handle) };
            shelf::add(&files);
            tools::open(hwnd, "shelf");
            LRESULT(0)
        }
        WM_DROPFILES => {
            on_drop(HDROP(wparam.0 as *mut _));
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The tooltip never takes the mouse or the focus: the dock under it keeps both.
extern "system" fn tip_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod attention_tests {
    use super::*;

    #[test]
    fn front_application_clears() {
        assert_eq!(attention_step(Duration::from_secs(1), Duration::from_secs(1), true), Step::Clear);
    }

    #[test]
    fn old_request_clears() {
        assert_eq!(attention_step(Duration::from_secs(31), Duration::from_secs(1), false), Step::Clear);
    }

    #[test]
    fn pause_over_bounces() {
        assert_eq!(attention_step(Duration::from_secs(10), Duration::from_secs(6), false), Step::Bounce);
    }

    #[test]
    fn recent_bounce_waits() {
        assert_eq!(attention_step(Duration::from_secs(10), Duration::from_secs(2), false), Step::Wait);
    }
}
