//! Reminders: up to 256, once, every day or every week, kept in `%APPDATA%\moorlet\reminders.json`.
//! A background watch shows a notification when one falls due, including those missed while the
//! PC slept; a repeating one then moves to its next date, the others go.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::dates;
use crate::tools;

const FILE: &str = "reminders.json";
pub const MAX: usize = 256;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Reminder {
    pub text: String,
    /// When, in Unix milliseconds.
    pub due: u64,
    /// Every this many days (1, 7), or 0 for once.
    #[serde(default)]
    pub every: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct Store {
    reminders: Vec<Reminder>,
}

/// The reminders, soonest first.
pub fn all() -> Vec<Reminder> {
    let mut list = tools::load::<Store>(FILE).reminders;
    list.sort_by_key(|r| r.due);
    list
}

fn save(list: Vec<Reminder>) {
    tools::save(FILE, &Store { reminders: list });
}

/// Reads a line such as « 18:30 Appeler », « demain 9:00 Dentiste », « dans 10 min Pause »,
/// « chaque jour 8:00 Médicament » or « chaque semaine lundi 9:00 Point », as of `now`.
pub fn parse(line: &str, now: u64) -> Option<Reminder> {
    let lower = line.trim().to_lowercase();
    let (every, rest) = if let Some(r) = lower.strip_prefix("chaque jour") {
        (1, &line.trim()[line.trim().len() - r.len()..])
    } else if let Some(r) = lower.strip_prefix("chaque semaine") {
        (7, &line.trim()[line.trim().len() - r.len()..])
    } else {
        (0, line.trim())
    };
    let when = dates::parse(rest, now, true)?;
    let text = if when.rest.is_empty() { "Rappel".to_string() } else { when.rest };
    // A whole day rings at 9:00.
    let due = if when.all_day { when.start + 9 * 3_600_000 } else { when.start };
    (due > now || every > 0).then_some(Reminder { text, due: next(due, every, now), every })
}

/// The first date after `now`, stepping `every` days from `due` (or `due` itself, once).
fn next(mut due: u64, every: u64, now: u64) -> u64 {
    if every > 0 {
        while due <= now {
            due += every * 86_400_000;
        }
    }
    due
}

/// Adds `r`; false when the list is full.
pub fn add(r: Reminder) -> bool {
    let mut list = all();
    if list.len() >= MAX {
        return false;
    }
    list.push(r);
    save(list);
    true
}

/// Removes the reminder at `index` in `all()`'s order.
pub fn remove(index: usize) {
    let mut list = all();
    if index < list.len() {
        list.remove(index);
        save(list);
    }
}

/// The reminders due at `now`, and the list as it stays after them.
fn due(list: Vec<Reminder>, now: u64) -> (Vec<Reminder>, Vec<Reminder>) {
    let mut fired = Vec::new();
    let mut kept = Vec::new();
    for r in list {
        if r.due <= now {
            if r.every > 0 {
                kept.push(Reminder { due: next(r.due, r.every, now), ..r.clone() });
            }
            fired.push(r);
        } else {
            kept.push(r);
        }
    }
    (fired, kept)
}

/// Starts the watch (call once).
pub fn start() {
    std::thread::spawn(|| {
        loop {
            let now = dates::now_ms();
            let list = all();
            if list.iter().any(|r| r.due <= now) {
                let (fired, kept) = due(list, now);
                save(kept);
                for r in fired {
                    let _ = crate::alerts::notify(&r.text, &format!("Rappel de {}", dates::short(r.due)));
                }
            }
            std::thread::sleep(Duration::from_secs(10));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_become_reminders() {
        let now = dates::to_ms(dates::Local { year: 2026, month: 12, day: 18, hour: 10, minute: 0 });
        let r = parse("dans 10 min Pause café", now).unwrap();
        assert_eq!((r.due - now, r.text.as_str(), r.every), (600_000, "Pause café", 0));
        let r = parse("chaque jour 8:00 Médicament", now).unwrap();
        assert_eq!(r.every, 1);
        assert_eq!(dates::local(r.due).day, 19);
        assert_eq!(r.text, "Médicament");
        assert!(parse("pas de date", now).is_none());
    }

    #[test]
    fn due_reminders_fire_and_repeat() {
        let day = 86_400_000;
        let list = vec![
            Reminder { text: "une fois".into(), due: 100, every: 0 },
            Reminder { text: "chaque jour".into(), due: 100, every: 1 },
            Reminder { text: "plus tard".into(), due: 10 * day, every: 0 },
        ];
        let (fired, kept) = due(list, 1000);
        assert_eq!(fired.len(), 2);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().any(|r| r.text == "chaque jour" && r.due == 100 + day));
    }
}
