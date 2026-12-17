//! The weather where the user chose, for the menu bar, from Open-Meteo (open-meteo.com, free,
//! no key; data under CC BY 4.0).
//!
//! Where: the PC's own position from Windows' location service, when the user lets Moorlet use it
//! (`set_use_location`, on by default) and Windows allows it; otherwise the town the user chose by
//! name (`search`, Open-Meteo's geocoding), kept in the settings. A background thread fetches the
//! current conditions, today's range and the next hours every `EVERY`, or at once after either
//! changes; the bar reads the last answer (`current`). Coordinates are sent rounded to two
//! decimals (about 1 km).

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator};
use windows::Foundation::TimeSpan;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::*;

use crate::settings::Place;

const EVERY: Duration = Duration::from_secs(15 * 60);

/// The weather at the chosen place.
#[derive(Clone, Debug)]
pub struct Weather {
    pub place: String,
    pub glyph: char,
    pub description: String,
    pub temperature: f64,
    pub low: f64,
    pub high: f64,
    /// The next hours: hour of day, glyph, temperature.
    pub hours: Vec<(u32, char, f64)>,
}

/// The name shown for the PC's own position (Open-Meteo does not name a point).
pub const HERE: &str = "Ma position";

struct Shared {
    place: Option<Place>,
    weather: Option<Weather>,
}

static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
static CHANGED: AtomicBool = AtomicBool::new(true);
static USE_LOCATION: AtomicBool = AtomicBool::new(true);
/// Windows' answer about location for Moorlet, as a GeolocationAccessStatus (0: not asked yet).
static LOCATION_ACCESS: AtomicI32 = AtomicI32::new(0);

/// Whether Windows lets Moorlet use the PC's position, as last asked.
#[derive(Clone, Copy, PartialEq)]
pub enum LocationAccess {
    Unknown,
    Allowed,
    Denied,
}

pub fn location_access() -> LocationAccess {
    match GeolocationAccessStatus(LOCATION_ACCESS.load(Ordering::Relaxed)) {
        GeolocationAccessStatus::Allowed => LocationAccess::Allowed,
        GeolocationAccessStatus::Denied => LocationAccess::Denied,
        _ => LocationAccess::Unknown,
    }
}

/// Lets the weather follow the PC's position (when Windows allows it), or not; reads it again at once.
pub fn set_use_location(on: bool) {
    USE_LOCATION.store(on, Ordering::Relaxed);
    CHANGED.store(true, Ordering::Relaxed);
}

/// The PC's position from Windows' location service, as a place named `HERE`; None when Windows
/// does not allow it or cannot tell. A position up to 10 minutes old is good enough.
fn locate() -> Option<Place> {
    let access = Geolocator::RequestAccessAsync().ok()?.join().ok()?;
    LOCATION_ACCESS.store(access.0, Ordering::Relaxed);
    if access != GeolocationAccessStatus::Allowed {
        return None;
    }
    let minutes = |m: u64| TimeSpan::from(Duration::from_secs(m * 60));
    let seconds = |s: u64| TimeSpan::from(Duration::from_secs(s));
    let position = Geolocator::new().ok()?.GetGeopositionAsyncWithAgeAndTimeout(minutes(10), seconds(15)).ok()?.join().ok()?;
    let point = position.Coordinate().ok()?.Point().ok()?.Position().ok()?;
    Some(Place { name: HERE.to_string(), latitude: point.Latitude, longitude: point.Longitude })
}

fn shared() -> &'static Mutex<Shared> {
    SHARED.get_or_init(|| Mutex::new(Shared { place: None, weather: None }))
}

/// Starts the background reader for `place` (call once).
pub fn start(place: Option<Place>) {
    set_place(place);
    std::thread::spawn(|| {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let mut last = Instant::now() - EVERY;
        loop {
            if CHANGED.swap(false, Ordering::Relaxed) || last.elapsed() >= EVERY {
                last = Instant::now();
                let chosen = shared().lock().ok().and_then(|s| s.place.clone());
                // The PC's position first, when allowed; the chosen town otherwise.
                let here = if USE_LOCATION.load(Ordering::Relaxed) { locate() } else { None };
                let place = here.or(chosen);
                let weather = place.as_ref().and_then(|p| fetch(p).ok());
                if let Ok(mut s) = shared().lock() {
                    // Keep the last reading through a failed fetch, unless the place changed.
                    if weather.is_some() || place.is_none() || s.weather.as_ref().is_some_and(|w| Some(&w.place) != place.as_ref().map(|p| &p.name)) {
                        s.weather = weather;
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// Chooses the place to show (None: no weather), and reads its weather at once.
pub fn set_place(place: Option<Place>) {
    if let Ok(mut s) = shared().lock() {
        s.place = place;
    }
    CHANGED.store(true, Ordering::Relaxed);
}

/// The weather as last read.
pub fn current() -> Option<Weather> {
    shared().lock().ok().and_then(|s| s.weather.clone())
}

/// `url` is `https://host/path?query`.
fn get_json(url: &str) -> Result<Value> {
    let rest = url.strip_prefix("https://").ok_or_else(|| Error::new(E_FAIL, "not an https address"))?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let text = crate::http::get(host, path)?;
    serde_json::from_str(&text).map_err(|e| Error::new(E_FAIL, e.to_string()))
}

fn fetch(place: &Place) -> Result<Weather> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.2}&longitude={:.2}\
         &current=temperature_2m,weather_code,is_day&hourly=temperature_2m,weather_code,is_day\
         &daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=2",
        place.latitude, place.longitude
    );
    let json = get_json(&url)?;
    let now = &json["current"];
    let code = now["weather_code"].as_u64().unwrap_or(0);
    let day = now["is_day"].as_u64().unwrap_or(1) == 1;
    let (glyph, description) = describe(code, day);

    // The next four whole hours after the current one ("2026-12-15T14:00").
    let current_time = now["time"].as_str().unwrap_or("");
    let times = json["hourly"]["time"].as_array().cloned().unwrap_or_default();
    let start = times.iter().position(|t| t.as_str().unwrap_or("") > current_time).unwrap_or(times.len());
    let hours = (start..(start + 4).min(times.len()))
        .map(|i| {
            let hour = times[i].as_str().and_then(|t| t.get(11..13)).and_then(|h| h.parse().ok()).unwrap_or(0);
            let code = json["hourly"]["weather_code"][i].as_u64().unwrap_or(0);
            let day = json["hourly"]["is_day"][i].as_u64().unwrap_or(1) == 1;
            (hour, describe(code, day).0, json["hourly"]["temperature_2m"][i].as_f64().unwrap_or(0.0))
        })
        .collect();

    Ok(Weather {
        place: place.name.clone(),
        glyph,
        description: description.to_string(),
        temperature: now["temperature_2m"].as_f64().unwrap_or(0.0),
        low: json["daily"]["temperature_2m_min"][0].as_f64().unwrap_or(0.0),
        high: json["daily"]["temperature_2m_max"][0].as_f64().unwrap_or(0.0),
        hours,
    })
}

/// A WMO weather code as a Segoe UI Symbol glyph and a French description.
fn describe(code: u64, day: bool) -> (char, &'static str) {
    match code {
        0 if day => ('\u{2600}', "Ciel dégagé"),
        0 => ('\u{263E}', "Ciel dégagé"),
        1 | 2 if day => ('\u{26C5}', "Partiellement nuageux"),
        1 | 2 => ('\u{2601}', "Partiellement nuageux"),
        3 => ('\u{2601}', "Couvert"),
        45 | 48 => ('\u{1F32B}', "Brouillard"),
        51..=57 => ('\u{1F326}', "Bruine"),
        61..=67 => ('\u{1F327}', "Pluie"),
        80..=82 => ('\u{1F327}', "Averses"),
        71..=77 | 85 | 86 => ('\u{1F328}', "Neige"),
        95..=99 => ('\u{1F329}', "Orage"),
        _ => ('\u{2601}', "Nuageux"),
    }
}

/// Places matching `name`, most likely first, named with their region and country.
pub fn search(name: &str) -> Result<Vec<Place>> {
    let query: String = name.trim().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '\'' { c } else { ' ' }).collect();
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?count=6&language=fr&format=json&name={}", query.split_whitespace().collect::<Vec<_>>().join("+"));
    let json = get_json(&url)?;
    let results = json["results"].as_array().cloned().unwrap_or_default();
    Ok(results
        .iter()
        .filter_map(|r| {
            let name = r["name"].as_str()?;
            let region = [r["admin1"].as_str(), r["country"].as_str()].into_iter().flatten().collect::<Vec<_>>().join(", ");
            Some(Place {
                name: if region.is_empty() { name.to_string() } else { format!("{name} ({region})") },
                latitude: r["latitude"].as_f64()?,
                longitude: r["longitude"].as_f64()?,
            })
        })
        .collect())
}
