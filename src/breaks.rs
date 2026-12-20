//! Break reminders: after a stretch of activity (keyboard or mouse used without a long enough
//! pause), a notification suggests a break. A pause at least as long as the break chosen starts
//! the count again. Nothing is shown while Windows says the user is busy (a full-screen game or
//! video, a presentation) or in Do Not Disturb. The choice is kept in `breaks.json`.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::{QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState};

use crate::panel::Row;
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;

pub const TOOL: Tool = Tool { key: "breaks", glyph: '\u{EC32}', name: "Pauses", rows, toggle, command };

const FILE: &str = "breaks.json";
/// The stretches of work offered, in minutes.
const WORK: [u64; 4] = [25, 50, 60, 90];
/// The breaks offered, in minutes.
const REST: [u64; 3] = [5, 10, 15];
/// After a reminder left unheeded, the next one.
const AGAIN: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
struct Options {
    on: bool,
    work: u64,
    rest: u64,
}

impl Default for Options {
    fn default() -> Self {
        Options { on: false, work: 50, rest: 5 }
    }
}

struct Count {
    /// Since when the user has been active without a real pause.
    since: Option<Instant>,
    last_reminder: Option<Instant>,
}

static COUNT: Mutex<Count> = Mutex::new(Count { since: None, last_reminder: None });

/// How long since the last key or mouse input.
fn idle() -> Duration {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut info).as_bool() {
            return Duration::ZERO;
        }
        let now = windows::Win32::System::SystemInformation::GetTickCount();
        Duration::from_millis(now.wrapping_sub(info.dwTime) as u64)
    }
}

/// Whether Windows lets notifications through now (not in a full-screen game, video or
/// presentation, nor in Do Not Disturb).
pub fn can_notify() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_ACCEPTS_NOTIFICATIONS) && !crate::notifications::quiet()
}

/// What one tick decides: whether to remind now. `idle` is the time since the last input.
fn step(count: &mut Count, options: Options, idle: Duration, now: Instant) -> bool {
    if !options.on {
        count.since = None;
        return false;
    }
    if idle >= Duration::from_secs(options.rest * 60) {
        count.since = None;
        count.last_reminder = None;
        return false;
    }
    let since = *count.since.get_or_insert(now);
    let worked = now.saturating_duration_since(since);
    let due = worked >= Duration::from_secs(options.work * 60) && count.last_reminder.is_none_or(|t| now.saturating_duration_since(t) >= AGAIN);
    if due {
        count.last_reminder = Some(now);
    }
    due
}

/// Starts watching (call once).
pub fn start() {
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_secs(15));
            let options: Options = tools::load(FILE);
            let remind = COUNT.lock().map(|mut c| step(&mut c, options, idle(), Instant::now())).unwrap_or(false);
            if remind && can_notify() {
                let _ = crate::alerts::notify("C'est l'heure d'une pause", &format!("Vous êtes actif depuis {} minutes : levez-vous {} minutes.", options.work, options.rest));
            }
        }
    });
}

/// Minutes of activity so far.
fn worked() -> Option<u64> {
    COUNT.lock().ok()?.since.map(|s| s.elapsed().as_secs() / 60)
}

const SWITCH: usize = 0;
const RESET: usize = 1;
const WORK_CHOICE: usize = 10;
const REST_CHOICE: usize = 20;

fn rows(base: usize, _: usize) -> Vec<Row> {
    let o: Options = tools::load(FILE);
    let mut rows = vec![Row::Toggle { id: base + SWITCH, glyph: Some('\u{EC32}'), text: "Me rappeler de faire des pauses".to_string(), on: o.on }];
    if o.on {
        let done = worked().unwrap_or(0);
        rows.push(Row::Meter {
            label: "Activité sans pause".to_string(),
            value: format!("{done} min"),
            fraction: (done as f32 / o.work as f32).min(1.0),
            colour: None,
            detail: Some(format!("Rappel à {} min · une pause de {} min remet à zéro", o.work, o.rest)),
        });
        rows.push(Row::Action { id: base + RESET, glyph: Some('\u{E72C}'), text: "Je viens de faire une pause".to_string() });
    }
    rows.push(Row::Section("Rappel après".to_string()));
    for (i, w) in WORK.iter().enumerate() {
        rows.push(Row::Toggle { id: base + WORK_CHOICE + i, glyph: None, text: format!("{w} minutes d'activité"), on: o.work == *w });
    }
    rows.push(Row::Section("Durée de la pause".to_string()));
    for (i, r) in REST.iter().enumerate() {
        rows.push(Row::Toggle { id: base + REST_CHOICE + i, glyph: None, text: format!("{r} minutes"), on: o.rest == *r });
    }
    rows.push(Row::Note("Rien en plein écran ni en Ne pas déranger".to_string()));
    rows
}

fn toggle(offset: usize) {
    let mut o: Options = tools::load(FILE);
    match offset {
        SWITCH => o.on = !o.on,
        RESET => {
            if let Ok(mut c) = COUNT.lock() {
                c.since = None;
                c.last_reminder = None;
            }
            return;
        }
        x if (WORK_CHOICE..WORK_CHOICE + WORK.len()).contains(&x) => o.work = WORK[x - WORK_CHOICE],
        x if (REST_CHOICE..REST_CHOICE + REST.len()).contains(&x) => o.rest = REST[x - REST_CHOICE],
        _ => return,
    }
    tools::save(FILE, &o);
}

fn command(_: HWND, _: usize) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_stretch_reminds_and_a_pause_resets() {
        let o = Options { on: true, work: 50, rest: 5 };
        let mut c = Count { since: None, last_reminder: None };
        let t0 = Instant::now();
        let busy = Duration::from_secs(1);
        assert!(!step(&mut c, o, busy, t0));
        assert!(!step(&mut c, o, busy, t0 + Duration::from_secs(49 * 60)));
        assert!(step(&mut c, o, busy, t0 + Duration::from_secs(50 * 60)));
        // Not again right away.
        assert!(!step(&mut c, o, busy, t0 + Duration::from_secs(51 * 60)));
        assert!(step(&mut c, o, busy, t0 + Duration::from_secs(61 * 60)));
        // A real pause starts again.
        assert!(!step(&mut c, o, Duration::from_secs(5 * 60), t0 + Duration::from_secs(70 * 60)));
        assert!(c.since.is_none());
    }
}
