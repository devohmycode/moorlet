//! The next appointments of the calendars Windows keeps (the accounts added to Windows' Calendar
//! or Outlook app), for the clock's panel.
//!
//! They are read on a thread of their own every `EVERY`, read-only, and kept for the panel.

use std::sync::Mutex;
use std::time::Duration;

use windows::ApplicationModel::Appointments::{AppointmentManager, AppointmentProperties, AppointmentStoreAccessType, FindAppointmentsOptions};
use windows::Foundation::{DateTime, TimeSpan};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

const EVERY: Duration = Duration::from_secs(300);
/// How far ahead appointments are looked for.
const AHEAD_DAYS: i64 = 7;
/// How many are kept.
const KEPT: u32 = 8;

/// An appointment: its title, where, when it starts and ends (Unix milliseconds), all day or not.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub title: String,
    pub place: String,
    pub start: u64,
    pub end: u64,
    pub all_day: bool,
}

/// The appointments last read, or why none could be.
static LATEST: Mutex<Option<Result<Vec<Event>, String>>> = Mutex::new(None);

/// Starts the background reader (call once).
pub fn start() {
    std::thread::spawn(|| {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        loop {
            let read = upcoming().map_err(|e| e.message());
            if let Ok(mut latest) = LATEST.lock() {
                *latest = Some(read);
            }
            std::thread::sleep(EVERY);
        }
    });
}

/// The appointments last read (None before the first reading).
pub fn latest() -> Option<Result<Vec<Event>, String>> {
    LATEST.lock().ok().and_then(|l| l.clone())
}

/// FILETIME ticks (100 ns since 1601) to Unix milliseconds, and back.
const EPOCH_TICKS: i64 = 116_444_736_000_000_000;

fn unix_ms(time: DateTime) -> u64 {
    ((time.UniversalTime - EPOCH_TICKS) / 10_000).max(0) as u64
}

/// The next appointments, from now to `AHEAD_DAYS` ahead, soonest first; those under way included.
fn upcoming() -> windows::core::Result<Vec<Event>> {
    let store = AppointmentManager::RequestStoreAsync(AppointmentStoreAccessType::AllCalendarsReadOnly)?.join()?;
    let options = FindAppointmentsOptions::new()?;
    let properties = options.FetchProperties()?;
    for property in [AppointmentProperties::Subject()?, AppointmentProperties::Location()?, AppointmentProperties::StartTime()?, AppointmentProperties::Duration()?, AppointmentProperties::AllDay()?] {
        properties.Append(&property)?;
    }
    options.SetMaxCount(KEPT)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let from = DateTime { UniversalTime: now * 10_000 + EPOCH_TICKS };
    let span = TimeSpan { Duration: AHEAD_DAYS * 24 * 3600 * 10_000_000 };
    let found = store.FindAppointmentsAsyncWithOptions(from, span, &options)?.join()?;
    let mut events: Vec<Event> = found
        .into_iter()
        .filter_map(|a| {
            let start = a.StartTime().ok()?;
            let length = a.Duration().map(|d| d.Duration).unwrap_or(0);
            Some(Event {
                title: a.Subject().map(|s| s.to_string()).unwrap_or_default(),
                place: a.Location().map(|s| s.to_string()).unwrap_or_default(),
                start: unix_ms(start),
                end: unix_ms(DateTime { UniversalTime: start.UniversalTime + length }),
                all_day: a.AllDay().unwrap_or(false),
            })
        })
        .collect();
    events.sort_by_key(|e| e.start);
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the calendars of the PC it runs on: run by hand (`--ignored`).
    #[test]
    #[ignore]
    fn reads_this_pc_s_calendars() {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let calendars = AppointmentManager::RequestStoreAsync(AppointmentStoreAccessType::AllCalendarsReadOnly)
            .and_then(|s| s.join())
            .and_then(|s| s.FindAppointmentCalendarsAsync()?.join())
            .map(|c| c.Size().unwrap_or(0));
        println!("calendriers : {calendars:?}");
        match upcoming() {
            Ok(events) => println!("{} rendez-vous", events.len()),
            Err(e) => println!("refusé : {} ({:?})", e.message(), e.code()),
        }
    }
}

/// The local date and time of `ms` (Unix milliseconds): year, month, day, day of the week (0:
/// Sunday), hour, minute.
fn local(ms: u64) -> Option<(u16, u16, u16, u16, u16, u16)> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = ms as i64 * 10_000 + EPOCH_TICKS;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&file, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut here).ok()?;
    }
    Some((here.wYear, here.wMonth, here.wDay, here.wDayOfWeek, here.wHour, here.wMinute))
}

const DAYS: [&str; 7] = ["Dim.", "Lun.", "Mar.", "Mer.", "Jeu.", "Ven.", "Sam."];

/// When `event` takes place, seen from `now` (Unix milliseconds): "En cours", "15:30",
/// "Demain 09:00", "Ven. 14:00", with "Toute la journée" for a day-long one.
pub fn when(event: &Event, now: u64) -> String {
    let (Some(start), Some(today)) = (local(event.start), local(now)) else { return String::new() };
    let day = if (start.0, start.1, start.2) == (today.0, today.1, today.2) {
        None
    } else if local(now + 86_400_000).is_some_and(|t| (t.0, t.1, t.2) == (start.0, start.1, start.2)) {
        Some("Demain".to_string())
    } else {
        Some(DAYS[start.3 as usize % 7].to_string())
    };
    let hour = if event.all_day { "Toute la journée".to_string() } else { format!("{:02}:{:02}", start.4, start.5) };
    match day {
        None if !event.all_day && event.start <= now && now < event.end => "En cours".to_string(),
        None => hour,
        Some(day) => format!("{day} {}", if event.all_day { "· journée".to_string() } else { hour }),
    }
}
