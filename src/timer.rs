//! A countdown, started from the clock's panel: the bar shows the time left before the clock,
//! and a Windows notification says when it is over.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The durations offered, in minutes, and their names (25: a pomodoro).
pub const CHOICES: [(u64, &str); 4] = [(5, "5 minutes"), (15, "15 minutes"), (25, "Pomodoro · 25 minutes"), (60, "1 heure")];

/// The length of a focus session, in minutes.
pub const FOCUS_MINUTES: u64 = 25;

/// When the countdown ends and how long it lasts.
static RUNNING: Mutex<Option<(Instant, Duration)>> = Mutex::new(None);

/// The countdown running is a focus session: Do Not Disturb lasts as long, and the dock hides its counts.
static FOCUS: AtomicBool = AtomicBool::new(false);

pub fn start(minutes: u64) {
    let length = Duration::from_secs(minutes * 60);
    if let Ok(mut running) = RUNNING.lock() {
        *running = Some((Instant::now() + length, length));
    }
    // An ordinary countdown replaces a focus session.
    FOCUS.store(false, Ordering::Relaxed);
}

/// Starts a countdown that is a focus session.
pub fn start_focus(minutes: u64) {
    start(minutes);
    FOCUS.store(true, Ordering::Relaxed);
}

pub fn stop() {
    if let Ok(mut running) = RUNNING.lock() {
        *running = None;
    }
    FOCUS.store(false, Ordering::Relaxed);
}

/// Whether the countdown running is a focus session.
pub fn focused() -> bool {
    FOCUS.load(Ordering::Relaxed) && left().is_some()
}

/// The time left and the share of it gone (0 to 1), while a countdown runs.
pub fn left() -> Option<(Duration, f32)> {
    let (end, length) = (*RUNNING.lock().ok()?)?;
    let left = end.saturating_duration_since(Instant::now());
    Some((left, 1.0 - left.as_secs_f32() / length.as_secs_f32().max(1.0)))
}

/// "12:05", or "1:02:05" past an hour.
pub fn text(left: Duration) -> String {
    let s = left.as_secs();
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Ends a countdown whose time is up, with a notification (call every second).
pub fn check() {
    let over = RUNNING.lock().ok().and_then(|mut r| {
        let (end, length) = (*r)?;
        (Instant::now() >= end).then(|| {
            *r = None;
            length
        })
    });
    if let Some(length) = over {
        let minutes = length.as_secs() / 60;
        let title = if FOCUS.swap(false, Ordering::Relaxed) { "Séance de concentration terminée" } else { "Minuteur terminé" };
        std::thread::spawn(move || {
            let _ = crate::alerts::notify(title, &format!("{minutes} minute{} écoulée{}", if minutes > 1 { "s" } else { "" }, if minutes > 1 { "s" } else { "" }));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_time_left() {
        assert_eq!(text(Duration::from_secs(725)), "12:05");
        assert_eq!(text(Duration::from_secs(3725)), "1:02:05");
        assert_eq!(text(Duration::from_secs(9)), "0:09");
    }

    // One test for all of it: the countdown is global, so parallel tests would interfere.
    #[test]
    fn tells_a_focus_session_from_a_countdown() {
        start_focus(25);
        assert!(focused());
        stop();
        assert!(!focused());
        start_focus(25);
        start(5);
        assert!(!focused());
        stop();
    }
}
