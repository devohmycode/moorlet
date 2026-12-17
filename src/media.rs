//! What is playing, for the menu bar: the title and artist of the media session Windows shows in
//! its own media controls, and play/pause, previous and next for it.
//!
//! Asking the session for its properties takes a moment, so a background thread reads them every
//! `EVERY` and the bar reads the last answer (`current`). Commands run on their own thread.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::*;

const EVERY: Duration = Duration::from_secs(1);

/// The media session Windows considers current.
#[derive(Clone, PartialEq, Debug)]
pub struct Playing {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// The application playing it, as an AppUserModelID or an executable's name.
    pub app: String,
    pub can_previous: bool,
    pub can_next: bool,
    /// Where it was and how long it lasts, in seconds, when read (`read_at`); a duration of 0
    /// when the application does not tell (a live stream, some browsers).
    pub position: f64,
    pub duration: f64,
    pub read_at: Instant,
}

impl Playing {
    /// Where it is now: the position read, plus the time since while it plays.
    pub fn position_now(&self) -> f64 {
        let elapsed = if self.playing { self.read_at.elapsed().as_secs_f64() } else { 0.0 };
        if self.duration > 0.0 { (self.position + elapsed).min(self.duration) } else { self.position + elapsed }
    }
}

static LATEST: OnceLock<Mutex<Option<Playing>>> = OnceLock::new();

fn latest() -> &'static Mutex<Option<Playing>> {
    LATEST.get_or_init(|| Mutex::new(None))
}

/// Starts the background reader (once).
pub fn start() {
    std::thread::spawn(|| {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.join());
        let Ok(manager) = manager else { return };
        loop {
            let now = manager.GetCurrentSession().ok().and_then(|s| read(&s));
            if let Ok(mut slot) = latest().lock() {
                *slot = now;
            }
            std::thread::sleep(EVERY);
        }
    });
}

fn read(session: &GlobalSystemMediaTransportControlsSession) -> Option<Playing> {
    let properties = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = properties.Title().ok()?.to_string();
    if title.is_empty() {
        return None;
    }
    let info = session.GetPlaybackInfo().ok()?;
    let controls = info.Controls().ok();
    let playing = info.PlaybackStatus().ok() == Some(PlaybackStatus::Playing);
    // The timeline is as of its LastUpdatedTime: a playing position moves on from there.
    let (mut position, mut duration) = (0.0, 0.0);
    if let Ok(timeline) = session.GetTimelineProperties() {
        let seconds = |t: windows::Foundation::TimeSpan| t.Duration as f64 / 1e7;
        position = timeline.Position().map(seconds).unwrap_or(0.0);
        let start = timeline.StartTime().map(seconds).unwrap_or(0.0);
        duration = (timeline.EndTime().map(seconds).unwrap_or(0.0) - start).max(0.0);
        position = (position - start).max(0.0);
        if playing && let Ok(updated) = timeline.LastUpdatedTime() {
            let now = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
            let now = ((now.dwHighDateTime as i64) << 32 | now.dwLowDateTime as i64) as f64;
            let since = (now - updated.UniversalTime as f64) / 1e7;
            if (0.0..86_400.0).contains(&since) {
                position += since;
            }
        }
    }
    Some(Playing {
        title,
        artist: properties.Artist().map(|a| a.to_string()).unwrap_or_default(),
        playing,
        app: session.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default(),
        can_previous: controls.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(true),
        can_next: controls.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(true),
        position,
        duration,
        read_at: Instant::now(),
    })
}

/// The last session read; None when nothing plays or is paused.
pub fn current() -> Option<Playing> {
    latest().lock().ok().and_then(|p| p.clone())
}

#[derive(Clone, Copy)]
pub enum Command {
    PlayPause,
    Previous,
    Next,
}

/// Sends `command` to the current session, then reads it again so the bar follows at once.
pub fn send(command: Command) {
    std::thread::spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let run = || -> Result<()> {
            let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.join()?;
            let session = manager.GetCurrentSession()?;
            let op = match command {
                Command::PlayPause => session.TryTogglePlayPauseAsync()?,
                Command::Previous => session.TrySkipPreviousAsync()?,
                Command::Next => session.TrySkipNextAsync()?,
            };
            op.join()?;
            std::thread::sleep(Duration::from_millis(300));
            if let Ok(mut slot) = latest().lock() {
                *slot = read(&session);
            }
            Ok(())
        };
        let _ = run();
    });
}
