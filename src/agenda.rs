//! What the clock's panel adds to Windows' calendars: appointments kept by Moorlet itself
//! (`calendar.json`, up to 1 024, added with a line such as « 18/12 14:30-15:30 Dentiste »),
//! those of the online accounts connected (Google, Outlook, see `oauth`), and the reminders.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::calendar::Event;
use crate::dates;
use crate::panel::{self, Row};
use crate::reminders;
use crate::tools;
use windows::Win32::Foundation::HWND;

const FILE: &str = "calendar.json";
const MAX: usize = 1024;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Local {
    pub title: String,
    pub start: u64,
    /// Exclusive.
    pub end: u64,
    #[serde(default)]
    pub all_day: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct Store {
    events: Vec<Local>,
}

/// Appointments read from the online accounts, by account.
static ONLINE: Mutex<Vec<(String, Vec<Event>)>> = Mutex::new(Vec::new());
/// The last appointment removed, for « Annuler ».
static REMOVED: Mutex<Option<Local>> = Mutex::new(None);

/// Replaces what account `name` gave.
pub fn set_online(name: &str, events: Vec<Event>) {
    if let Ok(mut all) = ONLINE.lock() {
        all.retain(|(n, _)| n != name);
        all.push((name.to_string(), events));
    }
}

/// Forgets what account `name` gave (disconnected).
pub fn clear_online(name: &str) {
    if let Ok(mut all) = ONLINE.lock() {
        all.retain(|(n, _)| n != name);
    }
}

fn locals() -> Vec<Local> {
    let mut events = tools::load::<Store>(FILE).events;
    events.sort_by_key(|e| e.start);
    events
}

/// Windows' appointments, Moorlet's own and the online accounts', soonest first: as
/// `calendar::latest`, an error only when Windows' failed and there is nothing else.
pub fn events() -> Option<Result<Vec<Event>, String>> {
    let windows = crate::calendar::latest();
    let mut all: Vec<Event> = locals().into_iter().map(|l| Event { title: l.title, place: "Moorlet".to_string(), start: l.start, end: l.end, all_day: l.all_day }).collect();
    if let Ok(online) = ONLINE.lock() {
        for (_, events) in online.iter() {
            all.extend(events.iter().cloned());
        }
    }
    match windows {
        Some(Ok(w)) => all.extend(w),
        Some(Err(e)) if all.is_empty() => return Some(Err(e)),
        None if all.is_empty() => return None,
        _ => {}
    }
    all.sort_by_key(|e| e.start);
    all.dedup_by(|a, b| a.title == b.title && a.start == b.start);
    Some(Ok(all))
}

/// The clock panel's pages.
pub const PAGE_ADD: usize = 1;
pub const PAGE_REMINDERS: usize = 2;
pub const PAGE_ACCOUNTS: usize = 3;

// The clock panel's commands (it uses 1101 to 1130 itself).
const ADD_FIELD: usize = 1600;
const UNDO: usize = 1601;
const REMINDER_FIELD: usize = 1602;
/// Remove one of Moorlet's appointments: this plus its index.
const REMOVE: usize = 1700;
/// Remove a reminder: this plus its index.
const REMOVE_REMINDER: usize = 1800;
/// The accounts' own commands start here (see `oauth::rows`).
const ACCOUNTS: usize = 1900;

static SAID: Mutex<String> = Mutex::new(String::new());

fn say(text: &str) {
    if let Ok(mut s) = SAID.lock() {
        *s = text.to_string();
    }
}

fn said() -> Option<Row> {
    let s = SAID.lock().map(|s| s.clone()).unwrap_or_default();
    (!s.is_empty()).then_some(Row::Note(s))
}

/// The lines the clock's main page gets, leading to these pages.
pub fn links() -> Vec<Row> {
    let pending = reminders::all().len();
    vec![
        Row::Page { page: PAGE_ADD, glyph: Some('\u{E710}'), text: "Ajouter un rendez-vous".to_string() },
        Row::Page { page: PAGE_REMINDERS, glyph: Some('\u{E7ED}'), text: if pending > 0 { format!("Rappels ({pending})") } else { "Rappels".to_string() } },
        Row::Page { page: PAGE_ACCOUNTS, glyph: Some('\u{E77B}'), text: "Agendas en ligne".to_string() },
    ]
}

/// Page `p` of the clock's panel (1 and up).
pub fn page(p: usize) -> panel::Page {
    let mut rows = Vec::new();
    let title = match p {
        PAGE_ADD => {
            panel::stays_open(ADD_FIELD);
            rows.push(Row::Input { id: ADD_FIELD, placeholder: "« 18/12 14:30-15:30 Dentiste »".to_string(), value: String::new() });
            rows.push(Row::Note("Aussi : « demain 9:00 … », « lundi … », « 24/12 Réveillon »".to_string()));
            rows.extend(said());
            let now = dates::now_ms();
            let mine = locals();
            let upcoming: Vec<(usize, &Local)> = mine.iter().enumerate().filter(|(_, e)| e.end > now).take(10).collect();
            if !upcoming.is_empty() {
                rows.push(Row::Section("Rendez-vous ajoutés dans Moorlet".to_string()));
            }
            for (i, e) in upcoming {
                panel::dismissible(rows.len(), REMOVE + i);
                let when = if e.all_day { dates::long_date(&iso_of(e.start)) } else { dates::short(e.start) };
                rows.push(Row::Message { id: 0, title: tools::short(&e.title, 40), body: String::new(), time: when });
            }
            if REMOVED.lock().is_ok_and(|r| r.is_some()) {
                rows.push(Row::Action { id: UNDO, glyph: Some('\u{E7A7}'), text: "Annuler la suppression".to_string() });
            }
            "Ajouter un rendez-vous"
        }
        PAGE_REMINDERS => {
            panel::stays_open(REMINDER_FIELD);
            rows.push(Row::Input { id: REMINDER_FIELD, placeholder: "« 18:30 Appeler Paul »".to_string(), value: String::new() });
            rows.push(Row::Note("Aussi : « dans 10 min … », « demain 9:00 … », « chaque jour 8:00 … »".to_string()));
            rows.extend(said());
            let list = reminders::all();
            if list.is_empty() {
                rows.push(Row::Note("Aucun rappel".to_string()));
            }
            for (i, r) in list.iter().enumerate().take(20) {
                panel::dismissible(rows.len(), REMOVE_REMINDER + i);
                let every = match r.every {
                    1 => " · chaque jour",
                    7 => " · chaque semaine",
                    _ => "",
                };
                rows.push(Row::Message { id: 0, title: tools::short(&r.text, 40), body: String::new(), time: format!("{}{every}", dates::short(r.due)) });
            }
            "Rappels"
        }
        PAGE_ACCOUNTS => {
            rows.extend(crate::oauth::rows(ACCOUNTS));
            "Agendas en ligne"
        }
        _ => "",
    };
    panel::Page { title: Some(title.to_string()), rows }
}

fn iso_of(ms: u64) -> String {
    let t = dates::local(ms);
    dates::iso(t.year, t.month, t.day)
}

/// A line « 18/12 14:30-15:30 Titre » as an appointment (an hour long without an end).
pub fn parse(line: &str, now: u64) -> Option<Local> {
    let w = dates::parse(line, now, false)?;
    let title = if w.rest.is_empty() { "Rendez-vous".to_string() } else { w.rest };
    let end = w.end.filter(|&e| e > w.start).unwrap_or(w.start + 3_600_000);
    Some(Local { title, start: w.start, end, all_day: w.all_day })
}

/// A switch, an action or a field of these pages: whether it was one of theirs.
pub fn toggle(id: usize) -> bool {
    match id {
        ADD_FIELD => {
            let line = panel::typed();
            match parse(&line, dates::now_ms()) {
                Some(e) => {
                    let mut store: Store = tools::load(FILE);
                    if store.events.len() >= MAX {
                        say("1 024 rendez-vous au plus");
                    } else {
                        say(&format!("« {} » ajouté", e.title));
                        store.events.push(e);
                        tools::save(FILE, &store);
                    }
                }
                None if line.trim().is_empty() => {}
                None => say("Date non comprise : commencez par « 18/12 14:30 » ou « demain »"),
            }
        }
        UNDO => {
            if let Some(e) = REMOVED.lock().ok().and_then(|mut r| r.take()) {
                let mut store: Store = tools::load(FILE);
                store.events.push(e);
                tools::save(FILE, &store);
            }
        }
        REMINDER_FIELD => {
            let line = panel::typed();
            match reminders::parse(&line, dates::now_ms()) {
                Some(r) => {
                    let when = dates::short(r.due);
                    if reminders::add(r) {
                        say(&format!("Rappel le {when}"));
                    } else {
                        say("256 rappels au plus");
                    }
                }
                None if line.trim().is_empty() => {}
                None => say("Moment non compris : « 18:30 … », « dans 10 min … »"),
            }
        }
        i if (REMOVE..REMOVE + 10).contains(&i) => {
            let now = dates::now_ms();
            let mine = locals();
            if let Some((_, gone)) = mine.iter().enumerate().filter(|(_, e)| e.end > now).nth(i - REMOVE) {
                let gone = gone.clone();
                let mut store: Store = tools::load(FILE);
                store.events.retain(|e| *e != gone);
                tools::save(FILE, &store);
                if let Ok(mut r) = REMOVED.lock() {
                    *r = Some(gone);
                }
            }
        }
        i if (REMOVE_REMINDER..REMOVE_REMINDER + 20).contains(&i) => reminders::remove(i - REMOVE_REMINDER),
        i if (ACCOUNTS..ACCOUNTS + 100).contains(&i) => crate::oauth::toggle(i - ACCOUNTS),
        _ => return false,
    }
    true
}

/// A command of these pages, once the panel has closed.
pub fn command(hwnd: HWND, id: usize) {
    if (ACCOUNTS..ACCOUNTS + 100).contains(&id) {
        crate::oauth::command(hwnd, id - ACCOUNTS);
    }
}

/// Starts the background work (reminders, online calendars).
pub fn start() {
    reminders::start();
    crate::oauth::start();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_become_appointments() {
        let now = dates::to_ms(dates::Local { year: 2026, month: 12, day: 18, hour: 10, minute: 0 });
        let e = parse("19/12 14:30-15:30 Dentiste", now).unwrap();
        assert_eq!(e.title, "Dentiste");
        assert_eq!(e.end - e.start, 3_600_000);
        let e = parse("demain 9:00 Point", now).unwrap();
        assert_eq!(e.end - e.start, 3_600_000);
        let e = parse("24/12 Réveillon", now).unwrap();
        assert!(e.all_day);
        assert!(parse("Rien", now).is_none());
    }
}
