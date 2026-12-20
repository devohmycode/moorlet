//! Moorlet's options, kept between runs in `%APPDATA%\moorlet\settings.json`.
//! A missing file or option takes its default; an option added later reads its default from
//! files written before it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    /// The menu bar spans the screen's whole width at its top edge, and Windows keeps that strip
    /// for it (maximized windows start below it); otherwise it floats, narrower, below the edge.
    pub bar_full_width: bool,
    /// The place whose weather the bar shows when the PC's position is not used; none until the
    /// user chooses one.
    pub weather_place: Option<Place>,
    /// The weather follows the PC's position when Windows' location is on and allows Moorlet.
    #[serde(default = "yes")]
    pub weather_use_location: bool,
    /// The bar shows how much of their plan limits Claude Code and Codex have used.
    #[serde(default = "yes")]
    pub ai_usage: bool,
    /// Moorlet looks once a day for a newer release on GitHub and offers to install it.
    #[serde(default = "yes")]
    pub update_check: bool,
    /// The bar's parts the user left out: tray, hardware, devices, weather, media.
    pub bar_hidden: Vec<String>,
    /// Notification-area applications kept under the chevron rather than on the bar, by their
    /// executable's path in lower case.
    pub tray_in_chevron: Vec<String>,
    /// The screens' panel moves every screen's brightness together, with one slider.
    pub screens_linked: bool,
    /// The floating bar's width, in pixels at 100 %, as the user stretched it (none: the default).
    pub bar_width: Option<u32>,
    /// The order of the groups on the bar's right, as the user moved them (see `bar::group`).
    pub bar_order: Vec<String>,
    /// The spaces the user opened on the bar's right, in pixels at 100 %: before each group (by
    /// its key, see `bar::group`), and after the last ("_end").
    pub bar_gaps: std::collections::BTreeMap<String, f32>,
    /// The dock's icons at rest, in pixels at 100 % (from `DOCK_ICON_MIN` to `DOCK_ICON_MAX`).
    #[serde(default = "dock_icon")]
    pub dock_icon: u32,
    /// How large the icon under the pointer grows, in percent of its size at rest (from
    /// `DOCK_MAGNIFY_MIN` to `DOCK_MAGNIFY_MAX`; 100: not at all).
    #[serde(default = "dock_magnify")]
    pub dock_magnify: u32,
    /// The AI services' colours chosen by the user (0xRRGGBB), by service key; the others keep
    /// their brand's colour.
    pub brand_colours: std::collections::BTreeMap<String, u32>,
    /// The AI services the user hides (by key: "claude", "codex", "cursor"…): neither shown nor read.
    pub ai_hidden: Vec<String>,
    /// The order the AI services show in, by key, first to last; those missing come after.
    pub ai_order: Vec<String>,
    /// Other accounts of the AI services, each read from a folder of its own.
    pub ai_profiles: Vec<AiProfile>,
    /// The dock shows on each application's icon how many notifications the centre keeps for it.
    #[serde(default = "yes")]
    pub dock_badges: bool,
    /// The dock shows only the applications with a window on its own screen.
    pub dock_this_screen: bool,
    /// Which screens the bar is on: "primary" (the main one), "chosen" (`bar_screen`), "copy"
    /// (every screen, the same bar) or "each" (every screen, each naming its own application in
    /// front); see `bars::Mode`.
    pub bar_screens: String,
    /// The screen chosen for the bar, by its device name (`\\.\DISPLAY2`).
    pub bar_screen: Option<String>,
    /// The floating bar hides when the pointer leaves it, and comes back when the pointer comes
    /// to it (to the screen's top edge when it sits against it).
    pub bar_autohide: bool,
    /// The floating bar folds when the pointer leaves it: up to a few pixels when it sits against
    /// the screen's top edge, else narrowed to its logo; it unfolds when the pointer comes to it.
    pub bar_autofold: bool,
    /// With a bar of its own on each screen: what each other screen's bar shows, by the screen's
    /// device name. A screen without an entry shows what the main bar shows, less the
    /// notification area.
    pub screen_bars: std::collections::BTreeMap<String, ScreenBar>,
    /// Bar items shown only past a level, by group: "battery" only under this charge, "hardware"
    /// only once the processor or the memory reaches this use (percent).
    pub bar_thresholds: std::collections::BTreeMap<String, u32>,
    /// A Windows notification when an AI service's window reaches this share of its limit
    /// (percent; 0: none).
    #[serde(default = "ai_alert")]
    pub ai_alert: u32,
    /// The AI limit alerts already sent, so a restart does not send them again: "key|label|reset".
    pub ai_alerts_sent: Vec<String>,
    /// When Do Not Disturb, turned on from Moorlet for a while, turns off (Unix milliseconds).
    pub quiet_until: Option<u64>,
    /// Windows' taskbar stays hidden while Moorlet runs: the dock stands in for it.
    pub hide_taskbar: bool,
    /// The taskbar's hiding setting from before Moorlet hid it, kept while it is hidden so that a
    /// run that ended badly can still give it back (see `taskbar`).
    pub taskbar_state: Option<u32>,
    /// Temperatures in degrees Fahrenheit rather than Celsius.
    pub fahrenheit: bool,
    /// Network rates in megabits rather than megabytes a second.
    pub rate_in_bits: bool,
    /// The user's alerts: a Windows notification when a reading crosses a level, by reading
    /// (see `alerts::METRICS`); the level is in percent, degrees Celsius or megabytes a second,
    /// whatever the units shown.
    pub alerts: std::collections::BTreeMap<String, f64>,
    /// The hardware readings shown on the bar, by key (see `hw::ELEMENTS`).
    #[serde(default = "hw_bar")]
    pub hw_bar: Vec<String>,
    /// The hardware readings left out of the resources panel, by key.
    pub hw_panel_hidden: Vec<String>,
    /// The drives show how full they are rather than how busy (reading and writing).
    pub disk_space: bool,
    /// Keyboard shortcuts, by action (see `shortcuts::groups`): Windows' modifier flags
    /// (`MOD_CONTROL`…) and the virtual key.
    pub shortcuts: std::collections::BTreeMap<String, (u32, u32)>,
    /// The folder of the icon series the dock draws its applications with (one `.ico` per
    /// application, named after it, and their pictures in `PNG`); none: the applications' own icons.
    pub dock_series: Option<String>,
    /// The icons the user chose for the dock's applications, by the application's path in lower
    /// case: an icon's name in the series, a picture's full path, or "" for the application's own.
    pub dock_icon_choices: std::collections::BTreeMap<String, String>,
    /// While the dock stands in for the taskbar, a thin bar at its right end shows the desktop
    /// and brings the windows back, as the taskbar's corner does.
    #[serde(default = "yes")]
    pub dock_desktop: bool,
    /// How long the dock stays once the pointer has left it, before it slides away (milliseconds).
    #[serde(default = "dock_hide_delay")]
    pub dock_hide_delay: u32,
    /// How long the floating bar stays once the pointer has left it, before it hides or folds
    /// (milliseconds).
    #[serde(default = "bar_hide_delay")]
    pub bar_hide_delay: u32,
    /// How solid the dock's and the bars' glass is: an index into the glass levels (0, the most
    /// transparent, to 4, opaque).
    #[serde(default = "glass")]
    pub dock_glass: u8,
    #[serde(default = "glass")]
    pub bar_glass: u8,
    /// Whether the dock's and the bars' glass blurs what lies behind; without, it is clear.
    #[serde(default = "yes")]
    pub dock_blur: bool,
    #[serde(default = "yes")]
    pub bar_blur: bool,
    /// The glass's tint: "dark", "light", or "auto" (as Windows shows applications).
    #[serde(default = "tint")]
    pub tint: String,
    /// The Vistalet theme in use, by its name in the catalogue, and the name of its wallpaper
    /// applied; none once the dock's icons are changed apart from it.
    pub theme: Option<String>,
    pub theme_wallpaper: Option<String>,
    /// The Windows key pressed alone opens Moorlet's launcher rather than the Start menu.
    pub win_key_launcher: bool,
    /// The desktop's shortcuts and Windows' own desktop icons take the dock's series too.
    pub desktop_icons: bool,
    /// The dock anchored to the screen's bottom edge, its place held from the windows.
    pub dock_anchored: bool,
    /// The bar and the dock shown at all; one of them at least stays (Moorlet's options open
    /// from either).
    #[serde(default = "yes")]
    pub bar_enabled: bool,
    #[serde(default = "yes")]
    pub dock_enabled: bool,
    /// A clock with moving hands at the dock's end.
    pub dock_clock: bool,
    /// The clock takes the theme's own dial and hands, when the theme has them.
    #[serde(default = "yes")]
    pub dock_clock_theme: bool,
    /// The clock shows the time in figures rather than with hands.
    pub dock_clock_digital: bool,
}

/// The hardware readings on the bar until the user chooses: as before they could be chosen.
pub fn hw_bar() -> Vec<String> {
    ["cpu", "ram", "gpu"].map(String::from).to_vec()
}

/// What another screen's own bar shows: the parts it leaves out and the order of its groups, as
/// `Settings::bar_hidden` and `Settings::bar_order` are for the main bar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenBar {
    pub hidden: Vec<String>,
    pub order: Vec<String>,
    pub gaps: std::collections::BTreeMap<String, f32>,
    /// Spans its screen's whole width, or floats; none: as the main bar.
    pub full_width: Option<bool>,
}

/// Another account of an AI service: the folder its tool keeps its sign-in in, as when its folder
/// variable (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `GROK_HOME`) points there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiProfile {
    /// "claude#2": the service's key, '#', a number of its own; the key of its colour, its place
    /// and whether it is hidden.
    pub key: String,
    /// The service's key: "claude", "codex" or "grok".
    pub service: String,
    pub name: String,
    pub dir: String,
}

fn yes() -> bool {
    true
}

pub const DOCK_ICON_MIN: u32 = 32;
pub const DOCK_ICON_MAX: u32 = 80;

fn dock_icon() -> u32 {
    48
}

pub const DOCK_MAGNIFY_MIN: u32 = 100;
pub const DOCK_MAGNIFY_MAX: u32 = 250;
pub const DOCK_MAGNIFY_DEFAULT: u32 = 160;

fn dock_magnify() -> u32 {
    DOCK_MAGNIFY_DEFAULT
}

/// The longest delay before the dock or the bar hides (milliseconds).
pub const HIDE_DELAY_MAX: u32 = 5000;

fn glass() -> u8 {
    1
}

fn tint() -> String {
    "dark".to_string()
}

fn dock_hide_delay() -> u32 {
    800
}

fn bar_hide_delay() -> u32 {
    700
}

fn ai_alert() -> u32 {
    80
}

impl Default for Settings {
    fn default() -> Self {
        Settings { bar_full_width: false, weather_place: None, weather_use_location: true, ai_usage: true, update_check: true, bar_hidden: Vec::new(), tray_in_chevron: Vec::new(), screens_linked: false, bar_width: None, bar_order: Vec::new(), bar_gaps: Default::default(), dock_icon: dock_icon(), dock_magnify: dock_magnify(), brand_colours: Default::default(), ai_hidden: Vec::new(), ai_order: Vec::new(), ai_profiles: Vec::new(), dock_badges: true, dock_this_screen: false, bar_screens: String::new(), bar_screen: None, bar_autohide: false, bar_autofold: false, screen_bars: Default::default(), bar_thresholds: Default::default(), ai_alert: ai_alert(), ai_alerts_sent: Vec::new(), quiet_until: None, hide_taskbar: false, taskbar_state: None, fahrenheit: false, rate_in_bits: false, alerts: Default::default(), hw_bar: hw_bar(), hw_panel_hidden: Vec::new(), disk_space: false, shortcuts: Default::default(), dock_series: None, dock_icon_choices: Default::default(), dock_desktop: true, dock_hide_delay: dock_hide_delay(), bar_hide_delay: bar_hide_delay(), dock_glass: glass(), bar_glass: glass(), dock_blur: true, bar_blur: true, tint: tint(), theme: None, theme_wallpaper: None, win_key_launcher: false, desktop_icons: false, dock_anchored: false, bar_enabled: true, dock_enabled: true, dock_clock: false, dock_clock_theme: true, dock_clock_digital: false }
    }
}

/// A place chosen for the weather: its name (with region and country) and coordinates.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
}

fn file() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("moorlet").join("settings.json")
}

pub fn load() -> Settings {
    std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Writes the options; a failure only means the change is not kept for the next run.
pub fn save(settings: &Settings) {
    let path = file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(path, text);
    }
}
