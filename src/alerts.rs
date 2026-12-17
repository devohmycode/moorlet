//! A Windows notification when an AI service nears its limit.
//!
//! Each limit window of each service shown sends one notification when its use reaches the level
//! chosen (`Settings::ai_alert`), then none until it falls back under it (its window started
//! again). The windows already notified are kept with the options, so a restart sends nothing new.
//!
//! An application that is not packaged sends notifications under an id of its own, which Windows
//! shows by the name registered for it under `HKCU\Software\Classes\AppUserModelId\<id>`.

use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::core::HSTRING;

/// The levels offered, in percent (0: none).
pub const LEVELS: [u32; 4] = [0, 70, 80, 90];

/// The id Moorlet's notifications are sent under.
const SENDER: &str = "Moorlet";

/// The level after `level`, round the list, for a setting that cycles.
pub fn next_level(level: u32) -> u32 {
    let at = LEVELS.iter().position(|&l| l == level).unwrap_or(0);
    LEVELS[(at + 1) % LEVELS.len()]
}

/// Looks at the AI services' latest readings and notifies the windows that just reached the level.
pub fn check(app: &mut crate::App) {
    // The readings change every few minutes: a look every five seconds is enough.
    if app.bar_ticks % 5 != 0 || !app.settings.ai_usage {
        return;
    }
    let readings: Vec<(String, String, Vec<crate::ai::Window>)> = crate::ai::ordered(&crate::ai::current())
        .into_iter()
        .filter(|(key, ..)| crate::ai::shown(key))
        .map(|(key, name, _, reading)| (key, name, reading.windows))
        .collect();
    let before = app.settings.ai_alerts_sent.clone();
    let due = due(&mut app.settings.ai_alerts_sent, app.settings.ai_alert, &readings);
    if app.settings.ai_alerts_sent != before {
        crate::settings::save(&app.settings);
    }
    if !due.is_empty() {
        std::thread::spawn(move || {
            for (title, body) in due {
                if let Err(e) = notify(&title, &body) {
                    eprintln!("alert: {e}");
                }
            }
        });
    }
}

/// The notifications to send now, as (title, text), for windows at or over `level`; `sent` holds
/// those already sent ("key|label") and forgets those back under it.
fn due(sent: &mut Vec<String>, level: u32, readings: &[(String, String, Vec<crate::ai::Window>)]) -> Vec<(String, String)> {
    let mut due = Vec::new();
    for (key, name, windows) in readings {
        for window in windows {
            let id = format!("{key}|{}", window.label);
            let over = level > 0 && window.percent >= level as f64;
            let known = sent.contains(&id);
            if over && !known {
                sent.push(id);
                let title = format!("{name} : {} % du quota utilisé", window.percent.round().clamp(0.0, 100.0));
                let body = match window.resets_at {
                    Some(at) => format!("{} · réinitialisation {}", window.label, crate::ai::time_until(at)),
                    None => window.label.clone(),
                };
                due.push((title, body));
            } else if !over && known {
                sent.retain(|s| *s != id);
            }
        }
    }
    due
}

/// What a reading measures, for its unit and the way it crosses its level.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// A use in percent, alerting above the level.
    Percent,
    /// A temperature in degrees Celsius, alerting above the level, shown in the unit chosen.
    Celsius,
    /// A network rate in megabytes a second, alerting above the level, shown in the unit chosen.
    Rate,
    /// A charge in percent, alerting below the level.
    Below,
}

/// A reading the user can set an alert on, from the menu of its group on the bar.
pub struct Metric {
    pub key: &'static str,
    pub name: &'static str,
    /// The bar's group whose menu offers it (see `bar::group`).
    pub group: &'static str,
    pub kind: Kind,
    /// The levels offered, in the kind's own unit; any other can be typed.
    pub levels: &'static [f64],
}

pub const METRICS: [Metric; 10] = [
    Metric { key: "cpu", name: "Processeur", group: "hardware", kind: Kind::Percent, levels: &[50.0, 70.0, 80.0, 90.0, 95.0] },
    Metric { key: "ram", name: "Mémoire", group: "hardware", kind: Kind::Percent, levels: &[70.0, 80.0, 90.0, 95.0] },
    Metric { key: "gpu", name: "Carte graphique", group: "hardware", kind: Kind::Percent, levels: &[50.0, 70.0, 80.0, 90.0, 95.0] },
    Metric { key: "disk", name: "Activité d'un disque", group: "hardware", kind: Kind::Percent, levels: &[50.0, 70.0, 80.0, 90.0, 100.0] },
    Metric { key: "cpu_temp", name: "Température du processeur", group: "hardware", kind: Kind::Celsius, levels: &[60.0, 70.0, 80.0, 90.0] },
    Metric { key: "gpu_temp", name: "Température de la carte graphique", group: "hardware", kind: Kind::Celsius, levels: &[60.0, 70.0, 80.0, 90.0] },
    Metric { key: "zone_temp", name: "Température ACPI", group: "hardware", kind: Kind::Celsius, levels: &[50.0, 60.0, 70.0, 80.0] },
    Metric { key: "down", name: "Réception", group: "network", kind: Kind::Rate, levels: &[1.0, 5.0, 10.0, 50.0, 100.0] },
    Metric { key: "up", name: "Envoi", group: "network", kind: Kind::Rate, levels: &[1.0, 5.0, 10.0, 50.0] },
    Metric { key: "battery", name: "Batterie", group: "battery", kind: Kind::Below, levels: &[50.0, 30.0, 20.0, 10.0] },
];

/// A level of `kind` (in its own unit) as shown, in the units the user chose: "80 %", "176 °F",
/// "9,6 Mb/s".
pub fn level_text(kind: Kind, level: f64) -> String {
    match kind {
        Kind::Percent | Kind::Below => format!("{} %", trim(level)),
        Kind::Celsius => format!("{} {}", trim(crate::hw::in_unit(level)), crate::hw::temperature_unit()),
        Kind::Rate => format!("{} {}", trim(level * crate::hw::rate_in_unit(1e6)), crate::hw::rate_unit()),
    }
}

/// A level typed by the user, in the units shown, back in the kind's own unit; None when it is
/// not a number, or out of reach.
pub fn typed_level(kind: Kind, text: &str) -> Option<f64> {
    let digits: String = text.trim().chars().take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '.').collect();
    let value: f64 = digits.replace(',', ".").parse().ok()?;
    let level = match kind {
        Kind::Percent | Kind::Below => value,
        Kind::Celsius if crate::hw::FAHRENHEIT.load(std::sync::atomic::Ordering::Relaxed) => (value - 32.0) * 5.0 / 9.0,
        Kind::Celsius => value,
        Kind::Rate => value / crate::hw::rate_in_unit(1e6),
    };
    let fits = match kind {
        Kind::Percent | Kind::Below => (0.0..=100.0).contains(&level),
        Kind::Celsius => (0.0..=150.0).contains(&level),
        Kind::Rate => level > 0.0,
    };
    (fits && level > 0.0).then_some(level)
}

/// A number with a decimal comma, without a useless ",0".
fn trim(value: f64) -> String {
    let text = if (value - value.round()).abs() < 0.05 { format!("{value:.0}") } else { format!("{value:.1}") };
    text.replace('.', ",")
}

/// How long a reading must stay past its level before the alert, and back before it can alert
/// again: a short burst does not count, and a reading wavering on its level alerts once.
const HOLD: std::time::Duration = std::time::Duration::from_secs(10);

/// One alert's state: since when the reading is past its level (or back), and whether it alerted.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Watch {
    since: Option<std::time::Instant>,
    alerted: bool,
}

/// Whether to alert now, given whether the reading is past its level at `now`; moves `watch` on.
pub fn crossed(watch: &mut Watch, past: bool, now: std::time::Instant, hold: std::time::Duration) -> bool {
    // `since` counts from the last change between past and back: it means past when not yet
    // alerted, back once alerted.
    let changing = past != watch.alerted;
    if !changing {
        watch.since = None;
        return false;
    }
    let since = *watch.since.get_or_insert(now);
    if now.duration_since(since) < hold {
        return false;
    }
    watch.since = None;
    watch.alerted = past;
    past
}

/// Every reading an alert can be set on, now, in its kind's own unit; a reading Windows does not
/// give is left out. Several values for one reading (drives, thermal zones): the highest.
fn values() -> Vec<(&'static str, f64)> {
    let d = crate::hw::details();
    let p = crate::perf::readings();
    let mut values = Vec::new();
    let mut push = |key, value: Option<f64>| {
        if let Some(v) = value {
            values.push((key, v));
        }
    };
    push("cpu", d.cpu.map(f64::from));
    push("ram", d.memory.map(|m| m.2 as f64));
    push("gpu", d.gpu.as_ref().and_then(|g| g.load).map(f64::from));
    push("disk", p.drives.iter().map(|d| d.1).max().map(f64::from));
    push("cpu_temp", d.cpu_temperature.map(f64::from));
    push("gpu_temp", d.gpu.as_ref().and_then(|g| g.temperature).map(f64::from));
    push("zone_temp", p.zones.iter().map(|z| z.1).reduce(f64::max));
    push("down", p.network.map(|n| n.0 / 1e6));
    push("up", p.network.map(|n| n.1 / 1e6));
    let mut power = windows::Win32::System::Power::SYSTEM_POWER_STATUS::default();
    let battery = unsafe { windows::Win32::System::Power::GetSystemPowerStatus(&mut power) }.is_ok()
        && power.BatteryLifePercent <= 100
        // On mains power a low charge is on its way up: no alert.
        && power.ACLineStatus == 0;
    push("battery", battery.then_some(power.BatteryLifePercent as f64));
    values
}

thread_local! {
    static WATCHES: std::cell::RefCell<std::collections::HashMap<&'static str, Watch>> = std::cell::RefCell::new(Default::default());
}

/// Looks at the readings the user set alerts on and notifies those that crossed their level.
pub fn check_user(alerts: &std::collections::BTreeMap<String, f64>) {
    if alerts.is_empty() {
        return;
    }
    let now = std::time::Instant::now();
    let mut due = Vec::new();
    for (key, value) in values() {
        let Some(metric) = METRICS.iter().find(|m| m.key == key) else { continue };
        let Some(&level) = alerts.get(key) else { continue };
        let past = if metric.kind == Kind::Below { value <= level } else { value >= level };
        let hold = if metric.kind == Kind::Below { std::time::Duration::ZERO } else { HOLD };
        let alert = WATCHES.with(|w| crossed(w.borrow_mut().entry(key).or_default(), past, now, hold));
        if alert {
            let shown = match metric.kind {
                Kind::Percent | Kind::Below => format!("{value:.0} %"),
                Kind::Celsius => crate::hw::temperature(value),
                Kind::Rate => crate::hw::rate(value * 1e6),
            };
            let side = if metric.kind == Kind::Below { "Sous" } else { "Au-dessus de" };
            due.push((format!("{} : {shown}", metric.name), format!("{side} votre alerte à {}", level_text(metric.kind, level))));
        }
    }
    if !due.is_empty() {
        std::thread::spawn(move || {
            for (title, body) in due {
                if let Err(e) = notify(&title, &body) {
                    eprintln!("alert: {e}");
                }
            }
        });
    }
}

/// Sends a Windows notification with `title` and `body` under Moorlet's own id.
pub fn notify(title: &str, body: &str) -> windows::core::Result<()> {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    register_sender();
    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        escape(title),
        escape(body)
    );
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(SENDER))?.Show(&toast)
}

/// Names Moorlet's id for Windows, so its notifications show and say where they come from.
fn register_sender() {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    let key = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{SENDER}"));
    let name: Vec<u16> = SENDER.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            windows::core::w!("DisplayName"),
            REG_SZ.0,
            Some(name.as_ptr() as *const _),
            (name.len() * 2) as u32,
        );
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::Window;

    fn reading(percent: f64) -> Vec<(String, String, Vec<Window>)> {
        vec![("claude".into(), "Claude".into(), vec![Window { label: "Session".into(), percent, resets_at: None }])]
    }

    #[test]
    fn notifies_once_per_window_until_it_falls_back() {
        let mut sent = Vec::new();
        assert!(due(&mut sent, 80, &reading(60.0)).is_empty());
        let first = due(&mut sent, 80, &reading(81.4));
        assert_eq!(first, [("Claude : 81 % du quota utilisé".to_string(), "Session".to_string())]);
        assert!(due(&mut sent, 80, &reading(95.0)).is_empty());
        assert!(due(&mut sent, 80, &reading(3.0)).is_empty());
        assert!(sent.is_empty());
        assert_eq!(due(&mut sent, 80, &reading(80.0)).len(), 1);
        assert!(due(&mut Vec::new(), 0, &reading(99.0)).is_empty());
    }

    #[test]
    fn alerts_once_after_holding_and_again_only_after_holding_back() {
        use std::time::{Duration, Instant};
        let hold = Duration::from_secs(10);
        let t = Instant::now();
        let at = |s: u64| t + Duration::from_secs(s);
        let mut w = Watch::default();
        assert!(!crossed(&mut w, true, at(0), hold));
        // A burst shorter than the hold does not count, and starts again from zero.
        assert!(!crossed(&mut w, false, at(5), hold));
        assert!(!crossed(&mut w, true, at(6), hold));
        assert!(!crossed(&mut w, true, at(15), hold));
        assert!(crossed(&mut w, true, at(16), hold));
        assert!(!crossed(&mut w, true, at(60), hold));
        // Back under briefly: no new alert after.
        assert!(!crossed(&mut w, false, at(61), hold));
        assert!(!crossed(&mut w, true, at(62), hold));
        assert!(!crossed(&mut w, true, at(100), hold));
        // Back under long enough, then past again long enough: a new alert.
        assert!(!crossed(&mut w, false, at(101), hold));
        assert!(!crossed(&mut w, false, at(111), hold));
        assert!(!crossed(&mut w, true, at(112), hold));
        assert!(crossed(&mut w, true, at(122), hold));
        // Without a hold (the battery): at once.
        let mut b = Watch::default();
        assert!(crossed(&mut b, true, at(0), Duration::ZERO));
    }

    #[test]
    fn reads_typed_levels_in_the_units_shown() {
        use std::sync::atomic::Ordering;
        assert_eq!(typed_level(Kind::Percent, "85"), Some(85.0));
        assert_eq!(typed_level(Kind::Percent, " 72,5 %"), Some(72.5));
        assert_eq!(typed_level(Kind::Percent, "120"), None);
        assert_eq!(typed_level(Kind::Percent, "beaucoup"), None);
        crate::hw::FAHRENHEIT.store(true, Ordering::Relaxed);
        assert_eq!(typed_level(Kind::Celsius, "176"), Some(80.0));
        assert_eq!(level_text(Kind::Celsius, 80.0), "176 °F");
        crate::hw::FAHRENHEIT.store(false, Ordering::Relaxed);
        crate::hw::RATE_IN_BITS.store(true, Ordering::Relaxed);
        assert_eq!(typed_level(Kind::Rate, "80"), Some(10.0));
        assert_eq!(level_text(Kind::Rate, 1.5), "12 Mb/s");
        crate::hw::RATE_IN_BITS.store(false, Ordering::Relaxed);
        assert_eq!(level_text(Kind::Rate, 1.5), "1,5 Mo/s");
    }

    #[test]
    fn cycles_through_the_levels() {
        assert_eq!(next_level(0), 70);
        assert_eq!(next_level(90), 0);
        assert_eq!(next_level(42), 70);
    }
}
