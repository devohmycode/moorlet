//! The menu bar's content. On the left: the logo, with its menu, and the application in front,
//! with its. On the right: the notification area's applications, hardware readings, keyboard
//! language, network, sound, battery, notifications, then the date and time.
//!
//! The state is read every second (`read_status`); the bar is redrawn into one composition
//! surface only when it changed (`paint`). Icons are Segoe Fluent Icons glyphs, drawn with
//! DirectWrite like the text. A click on an item opens the matching Windows panel (`action`).

use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
use windows::UI::Composition::CompositionDrawingSurface;
use windows::Win32::Globalization::{GetDateFormatEx, GetLocaleInfoW, GetTimeFormatEx, LOCALE_SABBREVLANGNAME};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_ROUNDED_RECT};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::*;
use windows_numerics::Vector2;

use crate::icons::IconPainter;

/// What the bar shows, read from Windows.
#[derive(Clone, PartialEq, Default)]
pub struct Status {
    /// The keyboard language of the window in front, such as FRA.
    keyboard: String,
    network: char,
    sound: char,
    /// None on a PC without a battery.
    battery: Option<char>,
    /// The PC's battery is low (under a fifth) and not charging: its icon turns red.
    battery_low: bool,
    /// The battery's charge in percent; None without a battery.
    battery_percent: Option<u8>,
    /// The higher of the processor's and the memory's use, in percent.
    hardware_peak: Option<u32>,
    /// The day, date and time, short: "Mar 15.12 · 14:05" (the day in the user's language).
    clock: String,
    /// The name of the application in front, on the left after the logo (filled in by the caller,
    /// which keeps the names already read).
    pub app: String,
    /// Processor, memory and graphics card readings (see `hw`).
    hardware: String,
    /// Wireless devices' battery levels: a glyph for the kind of device and a percentage.
    devices: Vec<(char, u8)>,
    /// Unread notifications, shown as a badge on the bell (see `notifications`).
    unread: u32,
    /// Do Not Disturb is on: the bell is struck through.
    quiet: bool,
    /// The weather where the user chose: a Segoe UI Symbol glyph and the temperature (see `weather`).
    weather: Option<(char, i32)>,
    /// The audio visualizer's bars, shown in place of the music item's note while music plays.
    spectrum: Option<String>,
    /// The Tools item: its glyph (busy while an operation runs) and its badge's count (see `tools`).
    tools: Option<(char, u32)>,
    /// What is playing: whether it plays, and its title and artist (see `media`).
    media: Option<(bool, String)>,
    /// Claude Code's and Codex's session limits used: each tool's mark and percentage (see `ai`).
    ai: Vec<(char, u8)>,
    /// The virtual desktops' chips, in the desktops' order; empty (the group hidden) with fewer
    /// than two desktops (see `desktops`).
    desktops: Vec<String>,
    /// The desktop in front, by its index in `desktops`; none when Windows does not say.
    desktop: Option<usize>,
    /// The notification-area applications that get a cell, by their index in the caller's list
    /// (filled in by the caller, which draws their icons over the cells).
    pub tray: Vec<usize>,
    /// Some notification-area applications are kept under the chevron by the user's choice: the
    /// chevron stays to reach them.
    pub tray_more: bool,
    /// The screens' item is shown.
    pub display: bool,
    /// The AI cells' services, in the cells' order: key and name.
    pub ai_tools: Vec<(String, String)>,
    /// The groups the user took off the bar that no field above leaves out (see `group`).
    left_out: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Item {
    /// The anchor on the left: Moorlet's menu (shut down, settings…); right-click: Windows' own.
    Logo,
    /// The application in front: its menu (new window, minimize, quit…).
    App,
    /// A notification-area application, by its index in the caller's list.
    Tray(usize),
    /// The chevron before them: a panel with those that have no room on the bar.
    TrayMore,
    /// The hardware readings: Task Manager.
    Hardware,
    /// The weather: a menu with the forecast.
    Weather,
    /// What is playing: a menu with play/pause, previous and next.
    Media,
    /// A virtual desktop, by its index: a click goes to it, the wheel to the one before or after.
    Desktop(usize),
    /// The AI tools' plan limits: a menu with each window.
    Ai,
    /// Wireless devices' batteries: a menu naming each device.
    Devices,
    /// Moorlet's tools: a panel with the file shelf, notes, the calculator… (see `tools`).
    Tools,
    Keyboard,
    Network,
    Sound,
    Battery,
    /// The screens: brightness, night light and external screens' settings.
    Display,
    Notifications,
    Clock,
}

/// The groups of items on the bar's right, in their order by default. The user can move each
/// group as a whole (see `effective_order`).
const GROUPS: [&str; 15] = ["tray", "media", "desktops", "ai", "hardware", "devices", "weather", "tools", "keyboard", "network", "display", "sound", "battery", "notifications", "clock"];

/// The group an item of the bar's right belongs to; `None` for the logo and the application in
/// front, which stay on the left.
pub fn group(item: Item) -> Option<&'static str> {
    Some(match item {
        Item::Logo | Item::App => return None,
        Item::Tray(_) | Item::TrayMore => "tray",
        Item::Media => "media",
        Item::Desktop(_) => "desktops",
        Item::Ai => "ai",
        Item::Hardware => "hardware",
        Item::Devices => "devices",
        Item::Weather => "weather",
        Item::Tools => "tools",
        Item::Keyboard => "keyboard",
        Item::Network => "network",
        Item::Display => "display",
        Item::Sound => "sound",
        Item::Battery => "battery",
        Item::Notifications => "notifications",
        Item::Clock => "clock",
    })
}

/// Every group, in the order the user chose (`chosen`, saved), followed by those it does not
/// name yet in their order by default.
pub fn effective_order(chosen: &[String]) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    for key in chosen.iter().map(String::as_str).chain(GROUPS) {
        if GROUPS.contains(&key) && !order.iter().any(|k| k == key) {
            order.push(key.to_string());
        }
    }
    order
}

/// Where an item was drawn, in bar pixels, for hovering and clicking.
#[derive(Clone, Copy)]
pub struct Cell {
    pub item: Item,
    pub left: f32,
    pub right: f32,
}

const NOTIFICATIONS: char = '\u{EA8F}';
/// The bell struck through: Do Not Disturb.
const QUIET: char = '\u{E7ED}';
const CHEVRON: char = '\u{E70D}';
const DISPLAY: char = '\u{E7F4}';

pub fn read_status() -> Status {
    let ai_cells = ai_text(&crate::ai::current());
    let d = crate::desktops::read();
    let several = d.names.len() >= 2;
    Status {
        desktops: if several { d.names.iter().enumerate().map(|(i, name)| crate::desktops::label(i, name, Some(i) == d.current)).collect() } else { Vec::new() },
        desktop: if several { d.current } else { None },
        keyboard: keyboard_language(),
        network: network_glyph(),
        sound: sound_glyph(),
        battery: battery_glyph(),
        battery_low: battery_low(),
        battery_percent: battery_percent(),
        hardware_peak: crate::hw::peak(),
        clock: match crate::timer::left() {
            // A countdown runs: its time left before the clock.
            Some((left, _)) => {
                // A target during a focus session, a stopwatch for an ordinary countdown.
                let glyph = if crate::timer::focused() { '\u{1F3AF}' } else { '\u{23F1}' };
                format!("{glyph} {}   {}", crate::timer::text(left), clock_text())
            }
            None => clock_text(),
        },
        app: String::new(),
        hardware: crate::hw::readings(),
        devices: crate::devices::latest().into_iter().map(|d| (d.glyph, d.percent)).collect(),
        unread: crate::notifications::unread(),
        quiet: crate::notifications::quiet(),
        weather: crate::weather::current().map(|w| (w.glyph, w.temperature.round() as i32)),
        tools: Some(crate::tools::status()),
        spectrum: crate::visualizer::spectrum(),
        media: crate::media::current().map(|m| {
            let text = if m.artist.is_empty() { m.title } else { format!("{} — {}", m.title, m.artist) };
            (m.playing, text)
        }),
        ai: ai_cells.iter().map(|c| (c.0, c.1)).collect(),
        ai_tools: ai_cells.into_iter().map(|c| (c.2, c.3)).collect(),
        left_out: Vec::new(),
        tray: Vec::new(),
        tray_more: false,
        display: true,
    }
}

impl Status {
    /// The visualizer's new bars; whether they changed what the bar shows.
    pub fn set_spectrum(&mut self, bars: Option<String>) -> bool {
        let shown = self.media.as_ref().is_some_and(|m| m.0);
        let changed = self.spectrum != bars;
        self.spectrum = bars;
        changed && shown
    }

    /// Leaves out the parts named in `hidden` (tray, hardware, devices, weather, media).
    pub fn hide(&mut self, hidden: &[String]) {
        for key in hidden {
            match key.as_str() {
                "tray" => {
                    self.tray_more |= !self.tray.is_empty();
                    self.tray.clear();
                }
                "hardware" => self.hardware.clear(),
                "devices" => self.devices.clear(),
                "weather" => self.weather = None,
                "media" => self.media = None,
                "desktops" => self.desktops.clear(),
                "display" => self.display = false,
                other => self.left_out.push(other.to_string()),
            }
        }
    }

    /// Leaves out the items the user wants only past a level (see `Settings::bar_thresholds`):
    /// the battery while charged to `battery` or more, the hardware readings while the processor
    /// and the memory both stay under `hardware`.
    pub fn apply_thresholds(&mut self, thresholds: &std::collections::BTreeMap<String, u32>) {
        if let (Some(&limit), Some(percent)) = (thresholds.get("battery"), self.battery_percent)
            && percent as u32 >= limit
        {
            self.battery = None;
        }
        if let Some(&limit) = thresholds.get("hardware")
            && self.hardware_peak.is_none_or(|peak| peak < limit)
        {
            self.hardware.clear();
        }
    }
}

/// The groups that can be shown only past a level, with the levels offered: the battery under
/// a charge, the hardware readings over a use.
pub const THRESHOLDS: [(&str, &[u32]); 2] = [("battery", &[50, 30, 20]), ("hardware", &[50, 70, 90])];

/// Each signed-in service's first window used, after its mark: Claude Code, Codex, then the
/// other services signed in on this PC.
/// Each cell: the mark, the level, the service's key and name.
fn ai_text(usage: &crate::ai::Usage) -> Vec<(char, u8, String, String)> {
    crate::ai::ordered(usage)
        .into_iter()
        .filter_map(|(key, name, mark, reading)| {
            let first = reading.windows.first()?;
            Some((mark, first.percent.round().clamp(0.0, 100.0) as u8, key, name))
        })
        .collect()
}

/// How a level reads: fine, getting close, or nearly out.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Good,
    Warn,
    Bad,
}

/// A battery: green, amber under half, red under a fifth.
fn charge_tone(percent: u8) -> Tone {
    match percent {
        0..20 => Tone::Bad,
        20..50 => Tone::Warn,
        _ => Tone::Good,
    }
}

/// A plan limit used: plain under 70 %, amber from 70 %, red from 90 %.
fn usage_tone(percent: u8) -> Option<Tone> {
    match percent {
        0..70 => None,
        70..90 => Some(Tone::Warn),
        _ => Some(Tone::Bad),
    }
}

/// A tone's colour: lighter over a dark bar, deeper over a light one, so it stays readable.
fn tone_colour(tone: Tone, ink: D2D1_COLOR_F) -> D2D1_COLOR_F {
    let on_dark = ink.r + ink.g + ink.b > 1.5;
    let (r, g, b) = match (tone, on_dark) {
        (Tone::Good, true) => (0.42, 0.86, 0.60),
        (Tone::Warn, true) => (0.98, 0.75, 0.30),
        (Tone::Bad, true) => (0.98, 0.42, 0.42),
        (Tone::Good, false) => (0.06, 0.50, 0.26),
        (Tone::Warn, false) => (0.72, 0.42, 0.0),
        (Tone::Bad, false) => (0.78, 0.12, 0.12),
    };
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}


/// "Mar 15.12 · 14:05": the day's abbreviation in the user's language (capitalized, without its
/// dot), the day and month in figures, and the time.
fn clock_text() -> String {
    unsafe {
        let now = GetLocalTime();
        let mut day = [0u16; 32];
        let mut time = [0u16; 32];
        let d = GetDateFormatEx(PCWSTR::null(), Default::default(), Some(&now), w!("ddd"), Some(&mut day), PCWSTR::null());
        let t = GetTimeFormatEx(PCWSTR::null(), Default::default(), Some(&now), w!("HH:mm"), Some(&mut time));
        let part = |buf: &[u16], n: i32| String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize]);
        let day = part(&day, d);
        let day = day.trim_end_matches('.');
        let mut letters = day.chars();
        let day: String = letters.next().map(|f| f.to_uppercase().chain(letters).collect()).unwrap_or_default();
        format!("{day} {:02}.{:02} · {}", now.wDay, now.wMonth, part(&time, t))
    }
}

/// The input language of the window in front, as Windows abbreviates it (FRA, ENU, DEU…).
fn keyboard_language() -> String {
    unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let layout = GetKeyboardLayout(thread);
        let lang_id = (layout.0 as usize & 0xFFFF) as u32;
        let mut name = [0u16; 16];
        let n = GetLocaleInfoW(lang_id, LOCALE_SABBREVLANGNAME, Some(&mut name));
        if n <= 1 { String::new() } else { String::from_utf16_lossy(&name[..(n - 1) as usize]) }
    }
}

/// Wi-Fi bars by signal strength, Ethernet, or a crossed globe without Internet.
fn network_glyph() -> char {
    let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else { return '\u{F384}' };
    let level = profile.GetNetworkConnectivityLevel().unwrap_or(NetworkConnectivityLevel::None);
    if level != NetworkConnectivityLevel::InternetAccess && level != NetworkConnectivityLevel::ConstrainedInternetAccess {
        return '\u{F384}';
    }
    if !profile.IsWlanConnectionProfile().unwrap_or(false) {
        return '\u{E839}';
    }
    let bars = profile.GetSignalBars().and_then(|b| b.Value()).unwrap_or(5);
    match bars {
        0 | 1 => '\u{E872}',
        2 => '\u{E873}',
        3 => '\u{E874}',
        _ => '\u{E701}',
    }
}

/// The speaker with waves by volume, or crossed when muted.
fn sound_glyph() -> char {
    let level = unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .and_then(|e| e.GetDefaultAudioEndpoint(eRender, eConsole))
            .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None))
            .and_then(|v| Ok((v.GetMasterVolumeLevelScalar()?, v.GetMute()?.as_bool())))
    };
    match level {
        Err(_) => '\u{E74F}',
        Ok((_, true)) => '\u{E74F}',
        Ok((v, false)) if v < 0.01 => '\u{E992}',
        Ok((v, false)) if v < 0.34 => '\u{E993}',
        Ok((v, false)) if v < 0.67 => '\u{E994}',
        Ok(_) => '\u{E995}',
    }
}

/// The battery filled by tenths, with a bolt while charging; None without a battery.
fn battery_glyph() -> Option<char> {
    let mut power = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut power).ok()? };
    // Flag 128: no system battery. Percent 255: unknown.
    if power.BatteryFlag & 128 != 0 || power.BatteryLifePercent > 100 {
        return None;
    }
    let tenths = (power.BatteryLifePercent as u32 / 10).min(9);
    let charging = power.ACLineStatus == 1;
    let base = if charging { 0xEBAB } else { 0xE850 };
    char::from_u32(base + tenths)
}

/// The space before each item on the bar's right, and after the last, in pixels: before the
/// first item of each group, its gap in `gaps` (pixels at 100 %, by group); after the last, the
/// gap kept as "_end".
pub fn spaces(items: &[Item], gaps: &std::collections::BTreeMap<String, f32>, scale: f32) -> (Vec<f32>, f32) {
    let gap = |key: &str| gaps.get(key).copied().unwrap_or(0.0).max(0.0) * scale;
    let mut before = None;
    let spaces = items
        .iter()
        .map(|&item| {
            let g = group(item);
            let first = g != before;
            before = g;
            match g {
                Some(g) if first => gap(g),
                _ => 0.0,
            }
        })
        .collect();
    (spaces, gap("_end"))
}

/// The battery's charge in percent; None without a battery.
fn battery_percent() -> Option<u8> {
    let mut power = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut power).ok()? };
    (power.BatteryFlag & 128 == 0 && power.BatteryLifePercent <= 100).then_some(power.BatteryLifePercent)
}

/// Whether the battery is under a fifth and not charging.
fn battery_low() -> bool {
    let mut power = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut power) }.is_err() {
        return false;
    }
    power.BatteryFlag & 128 == 0 && power.BatteryLifePercent < 20 && power.ACLineStatus != 1
}

/// The Windows panel or page an item opens; `None` for the logo and the application, which open menus.
pub fn action(item: Item) -> Option<&'static str> {
    match item {
        Item::Logo | Item::App | Item::Tray(_) | Item::TrayMore | Item::Devices | Item::Weather | Item::Media | Item::Desktop(_) | Item::Ai | Item::Network | Item::Notifications | Item::Tools => None,
        Item::Display => Some("ms-settings:display"),
        Item::Hardware => Some("taskmgr.exe"),
        Item::Keyboard => Some("ms-settings:keyboard"),
        Item::Sound => Some("ms-settings:sound"),
        Item::Battery => Some("ms-settings:batterysaver"),
        Item::Clock => Some("ms-actioncenter:"),
    }
}

/// The logo: an anchor, for a dock where applications moor.
const LOGO: char = '\u{2693}';

/// Redraws the bar's content into `surface` (`width` x `height` pixels) in `ink`, with a soft
/// highlight behind the `hover`ed item; returns where each item went.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    painter: &IconPainter,
    surface: &CompositionDrawingSurface,
    width: f32,
    height: f32,
    scale: f32,
    status: &Status,
    ink: D2D1_COLOR_F,
    hover: Option<Item>,
    order: &[String],
    gaps: &std::collections::BTreeMap<String, f32>,
) -> Result<Vec<Cell>> {
    let dwrite = painter.dwrite();
    let format = |family: PCWSTR, weight: DWRITE_FONT_WEIGHT, size: f32| -> Result<IDWriteTextFormat> {
        unsafe {
            let f = dwrite.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
            f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(f)
        }
    };
    let icon_font = format(w!("Segoe Fluent Icons"), DWRITE_FONT_WEIGHT_NORMAL, 16.0 * scale)?;
    let text_font = format(w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0 * scale)?;
    let small_font = format(w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 11.5 * scale)?;

    let logo_font = format(w!("Segoe UI Symbol"), DWRITE_FONT_WEIGHT_NORMAL, 15.0 * scale)?;
    let badge_font = format(w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_BOLD, 9.0 * scale)?;
    let app_font = format(w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_BOLD, 13.0 * scale)?;

    // An item: what it is, what it shows, its font, and whether it gets a fixed square cell (icons)
    // rather than its text's width.
    type Entry<'a> = (Item, String, &'a IDWriteTextFormat, bool);

    // On the left: the logo, then the application in front (its name cut short if very long).
    let app_name: String = if status.app.chars().count() > 40 {
        status.app.chars().take(39).chain(std::iter::once('…')).collect()
    } else {
        status.app.clone()
    };
    let mut left: Vec<Entry> = vec![(Item::Logo, LOGO.to_string(), &logo_font, true)];
    if !app_name.is_empty() {
        left.push((Item::App, app_name, &app_font, false));
    }

    // On the right, left to right: notification-area applications (their icons are drawn over these
    // empty cells by the caller), hardware readings, then the status icons; the battery only where
    // there is one.
    // The chevron first (it leads to every notification-area application and to the choice of
    // those the bar shows), then the applications' cells.
    let mut right: Vec<Entry> = Vec::new();
    if !status.tray.is_empty() || status.tray_more {
        right.push((Item::TrayMore, CHEVRON.to_string(), &icon_font, true));
    }
    right.extend(status.tray.iter().map(|&i| (Item::Tray(i), String::new(), &icon_font, true)));
    if let Some((playing, text)) = &status.media {
        // A note while it plays, the pause sign while paused; a long title cut short.
        let glyph = if *playing { '\u{EC4F}' } else { '\u{E769}' };
        // The visualizer's bars, while it plays, in place of the note.
        let lead = match &status.spectrum {
            Some(bars) if *playing => bars.clone(),
            _ => glyph.to_string(),
        };
        let text: String = if text.chars().count() > 36 { text.chars().take(35).chain(std::iter::once('…')).collect() } else { text.clone() };
        right.push((Item::Media, format!("{lead}  {text}"), &small_font, false));
    }
    // One chip per virtual desktop: a square cell for a number, the text's width for a name.
    for (i, text) in status.desktops.iter().enumerate() {
        right.push((Item::Desktop(i), text.clone(), &small_font, text.chars().all(|c| c.is_ascii_digit())));
    }
    // Each AI tool and each device gets a cell of its own, for its own colour.
    for (glyph, percent) in &status.ai {
        right.push((Item::Ai, format!("{glyph} {percent} %"), &small_font, false));
    }
    if !status.hardware.is_empty() {
        right.push((Item::Hardware, status.hardware.clone(), &small_font, false));
    }
    // Each device's glyph (drawn in the icon font below) and its level.
    for (glyph, percent) in &status.devices {
        right.push((Item::Devices, format!("{glyph} {percent} %"), &small_font, false));
    }
    if let Some((glyph, temperature)) = status.weather {
        right.push((Item::Weather, format!("{glyph} {temperature} °"), &small_font, false));
    }
    if let Some((glyph, _)) = status.tools {
        right.push((Item::Tools, glyph.to_string(), &icon_font, true));
    }
    right.extend([
        (Item::Keyboard, status.keyboard.clone(), &small_font, false),
        (Item::Network, status.network.to_string(), &icon_font, true),
    ]);
    if status.display {
        right.push((Item::Display, DISPLAY.to_string(), &icon_font, true));
    }
    right.push((Item::Sound, status.sound.to_string(), &icon_font, true));
    if let Some(b) = status.battery {
        right.push((Item::Battery, b.to_string(), &icon_font, true));
    }
    let bell = if status.quiet { QUIET } else { NOTIFICATIONS };
    right.push((Item::Notifications, bell.to_string(), &icon_font, true));
    right.push((Item::Clock, status.clock.clone(), &text_font, false));
    // In the order the user chose, group by group; inside a group, as built above.
    right.retain(|entry| group(entry.0).is_none_or(|g| !status.left_out.iter().any(|k| k == g)));
    let order = effective_order(order);
    right.sort_by_key(|entry| group(entry.0).and_then(|g| order.iter().position(|k| k == g)).unwrap_or(order.len()));

    // Each item's layout and width: icons get a fixed square cell, text its measured width plus padding.
    let icon_cell = 30.0 * scale;
    let pad = 8.0 * scale;
    let lay = |entries: Vec<Entry>| -> Result<Vec<(Item, IDWriteTextLayout, f32)>> {
        let mut laid = Vec::new();
        for (item, text, font, fixed) in entries {
            let utf16 = crate::brands::glyphs(&text);
            let layout = unsafe { dwrite.CreateTextLayout(&utf16, font, 4096.0, height)? };
            crate::brands::apply(dwrite, &layout, &utf16);
            // Icon glyphs inside a text (the devices' kinds) take the icon font.
            for (at, unit) in utf16.iter().enumerate() {
                // The services' marks (U+F000…) have a font of their own (see `brands`).
                if (0xE000..=0xF8FF).contains(unit) && !(0xF000..=0xF0FF).contains(unit) && !fixed {
                    let range = DWRITE_TEXT_RANGE { startPosition: at as u32, length: 1 };
                    unsafe {
                        layout.SetFontFamilyName(w!("Segoe Fluent Icons"), range)?;
                        layout.SetFontSize(14.0 * scale, range)?;
                    }
                }
            }
            // The weather's glyph and the AI tools' marks are Segoe UI Symbol pictograms.
            if matches!(item, Item::Weather | Item::Ai) {
                let mut at = 0u32;
                for c in text.chars() {
                    let n = c.len_utf16() as u32;
                    if !c.is_ascii() && c != '°' && c != '\u{202F}' && c != '\u{A0}' && !('\u{F000}'..='\u{F0FF}').contains(&c) {
                        let range = DWRITE_TEXT_RANGE { startPosition: at, length: n };
                        unsafe {
                            layout.SetFontFamilyName(w!("Segoe UI Symbol"), range)?;
                            layout.SetFontSize(if item == Item::Weather { 15.0 } else { 13.0 } * scale, range)?;
                        }
                    }
                    at += n;
                }
            }
            let w = if fixed {
                icon_cell
            } else {
                let mut m = DWRITE_TEXT_METRICS::default();
                unsafe { layout.GetMetrics(&mut m)? };
                m.widthIncludingTrailingWhitespace.ceil() + 2.0 * pad
            };
            unsafe { layout.SetMaxWidth(w)? };
            laid.push((item, layout, w));
        }
        Ok(laid)
    };
    let edge = 8.0 * scale;
    let mut left = lay(left)?;
    let mut right = lay(right)?;
    let sum = |items: &[(Item, IDWriteTextLayout, f32)]| items.iter().map(|l| l.2).sum::<f32>();

    // When the bar is too short for everything: first the notification-area icons give way, the
    // first ones first, while the application's name keeps at least `min_name`; then the name is
    // shortened with an ellipsis; a name with no room left at all is dropped.
    let min_name = if left.len() > 1 { 120.0 * scale } else { 0.0 };
    let logo = left[0].2;
    // Then the hardware readings, what is playing, and the AI tools' limits.
    let order: [fn(Item) -> bool; 5] = [|i| matches!(i, Item::Tray(_)), |i| i == Item::Hardware, |i| i == Item::Media, |i| i == Item::Ai, |i| matches!(i, Item::Desktop(_))];
    for gives_way in order {
        while sum(&right) > width - 2.0 * edge - logo - min_name - pad
            && let Some(first) = right.iter().position(|l| gives_way(l.0))
        {
            right.remove(first);
        }
    }
    // The spaces the user opened between groups (see `spaces`), narrowed alike when there is not
    // room for all of them.
    let (mut spaces, mut end_space) = spaces(&right.iter().map(|l| l.0).collect::<Vec<_>>(), gaps, scale);
    let total = spaces.iter().sum::<f32>() + end_space;
    let room = (width - 2.0 * edge - logo - min_name - pad - sum(&right)).max(0.0);
    if total > room && total > 0.0 {
        let k = room / total;
        spaces.iter_mut().for_each(|s| *s *= k);
        end_space *= k;
    }
    let spaced = spaces.iter().sum::<f32>() + end_space;
    let name_room = width - 2.0 * edge - logo - sum(&right) - spaced - pad;
    if let Some(name) = left.get_mut(1)
        && name.2 > name_room
    {
        if name_room < 48.0 * scale {
            left.truncate(1);
        } else {
            unsafe {
                let ellipsis = dwrite.CreateEllipsisTrimmingSign(&app_font)?;
                let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                name.1.SetTrimming(&trimming, &ellipsis)?;
                name.1.SetMaxWidth(name_room - 2.0 * pad)?;
            }
            name.2 = name_room;
        }
    }

    let mut placed = Vec::new();
    let mut x = edge;
    for (item, layout, w) in left {
        // A shortened name is drawn inside its padding.
        let shift = if item == Item::App { (w - unsafe { layout.GetMaxWidth() }) / 2.0 } else { 0.0 };
        placed.push((item, layout, x + shift.max(0.0), w));
        x += w;
    }
    // Right-aligned, from the plate's rounded end inward, with the spaces before groups.
    let mut x = width - edge - sum(&right) - spaced;
    for ((item, layout, w), space) in right.into_iter().zip(spaces) {
        x += space;
        placed.push((item, layout, x, w));
        x += w;
    }

    painter.draw(surface, |dc, origin| unsafe {
        let brush = dc.CreateSolidColorBrush(&ink, None)?;
        let glow = dc.CreateSolidColorBrush(&D2D1_COLOR_F { a: 0.14, ..ink }, None)?;
        let chip = dc.CreateSolidColorBrush(&D2D1_COLOR_F { a: 0.22, ..ink }, None)?;
        let dim = dc.CreateSolidColorBrush(&D2D1_COLOR_F { a: 0.55, ..ink }, None)?;
        // The n-th device and AI cells show the n-th level of their list.
        let (mut device, mut tool) = (0usize, 0usize);
        for (item, layout, x, w) in &placed {
            let tone = match item {
                Item::Devices => {
                    device += 1;
                    status.devices.get(device - 1).map(|d| charge_tone(d.1))
                }
                Item::Ai => {
                    tool += 1;
                    status.ai.get(tool - 1).and_then(|a| usage_tone(a.1))
                }
                Item::Battery if status.battery_low => Some(Tone::Bad),
                _ => None,
            };
            let behind = matches!(item, Item::Desktop(i) if Some(*i) != status.desktop);
            let toned = match tone {
                Some(t) => Some(dc.CreateSolidColorBrush(&tone_colour(t, ink), None)?),
                None => None,
            };
            let brush = if behind { &dim } else { toned.as_ref().unwrap_or(&brush) };
            let left = origin.X + x;
            // The desktop in front: a filled chip behind its text.
            if matches!(item, Item::Desktop(i) if Some(*i) == status.desktop) {
                let inset = 5.0 * scale;
                let r = D2D_RECT_F { left, top: origin.Y + inset, right: left + w, bottom: origin.Y + height - inset };
                dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 6.0 * scale, radiusY: 6.0 * scale }, &chip);
            }
            if hover == Some(*item) {
                let inset = 5.0 * scale;
                let r = D2D_RECT_F { left, top: origin.Y + inset, right: left + w, bottom: origin.Y + height - inset };
                dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 6.0 * scale, radiusY: 6.0 * scale }, &glow);
            }
            // An AI cell's mark, its first character, in its service's colour; the level keeps its tone.
            if *item == Item::Ai
                && let Some((mark, _)) = status.ai.get(tool - 1)
            {
                let on_dark = ink.r + ink.g + ink.b > 1.5;
                crate::brands::paint(dc, layout, &mark.to_string().encode_utf16().collect::<Vec<_>>(), on_dark);
            }
            dc.DrawTextLayout(Vector2 { X: left, Y: origin.Y }, layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            // Unread notifications: a red badge with their number at the bell's top right.
            let count = match item {
                Item::Notifications => status.unread,
                Item::Tools => status.tools.map_or(0, |t| t.1),
                _ => 0,
            };
            if count > 0 {
                let r = 7.0 * scale;
                let centre = Vector2 { X: left + w * 0.66, Y: origin.Y + height * 0.32 };
                let red = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.91, g: 0.07, b: 0.14, a: 1.0 }, None)?;
                let ellipse = D2D1_ELLIPSE { point: centre, radiusX: r, radiusY: r };
                dc.FillEllipse(&ellipse, &red);
                let count = if count > 9 { "9+".to_string() } else { count.to_string() };
                let utf16: Vec<u16> = count.encode_utf16().collect();
                let badge = dwrite.CreateTextLayout(&utf16, &badge_font, 2.0 * r, 2.0 * r)?;
                let white = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
                dc.DrawTextLayout(Vector2 { X: centre.X - r, Y: centre.Y - r }, &badge, &white, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    })?;
    Ok(placed.iter().map(|(item, _, x, w)| Cell { item: *item, left: *x, right: x + w }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_chosen_order_then_the_rest() {
        let chosen = vec!["clock".to_string(), "nothing".to_string(), "tray".to_string(), "clock".to_string()];
        let order = effective_order(&chosen);
        assert_eq!(order.len(), GROUPS.len());
        assert_eq!(&order[..3], ["clock", "tray", "media"]);
        assert_eq!(order.last().map(String::as_str), Some("notifications"));
    }

    #[test]
    fn places_the_desktops_after_the_media() {
        let order = effective_order(&[]);
        let media = order.iter().position(|k| k == "media").unwrap();
        assert_eq!(order.get(media + 1).map(String::as_str), Some("desktops"));
        assert_eq!(group(Item::Desktop(3)), Some("desktops"));
    }

    #[test]
    fn hides_the_desktops() {
        let mut status = Status { desktops: vec!["1".into(), "2".into()], desktop: Some(0), ..Default::default() };
        status.hide(&["desktops".to_string()]);
        assert!(status.desktops.is_empty());
    }

    #[test]
    fn opens_spaces_before_groups() {
        let gaps = std::collections::BTreeMap::from([("sound".to_string(), 10.0), ("clock".to_string(), 4.0), ("_end".to_string(), 6.0)]);
        let items = [Item::Network, Item::Sound, Item::Sound, Item::Clock];
        let (spaces, end) = spaces(&items, &gaps, 2.0);
        assert_eq!(spaces, [0.0, 20.0, 0.0, 8.0]);
        assert_eq!(end, 12.0);
    }

    #[test]
    fn shows_items_only_past_their_level() {
        let mut status = Status::default();
        status.battery = Some('\u{E850}');
        status.hardware = "CPU 12 %".to_string();
        status.battery_percent = Some(45);
        status.hardware_peak = Some(40);
        let mut thresholds = std::collections::BTreeMap::new();
        thresholds.insert("battery".to_string(), 50);
        thresholds.insert("hardware".to_string(), 70);
        let mut kept = status.clone();
        kept.apply_thresholds(&thresholds);
        assert!(kept.battery.is_some());
        assert!(kept.hardware.is_empty());
        thresholds.insert("battery".to_string(), 30);
        status.hardware_peak = Some(85);
        status.apply_thresholds(&thresholds);
        assert!(status.battery.is_none());
        assert_eq!(status.hardware, "CPU 12 %");
    }
}
