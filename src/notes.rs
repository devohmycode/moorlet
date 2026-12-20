//! Notes and tasks: tasks for each day (up to 256 in all, 240 characters each), ticked when done,
//! and a free note, a plain text file opened in Notepad. Both stay on this PC, in clear, in
//! `%APPDATA%\moorlet` (`notes.json` and `notes.txt`). The export writes everything as text, in
//! the form Holmlet uses: a first line « Holmlet Notes 1 », one line per task, then the note.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::dates;
use crate::panel::{self, Button, Row};
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;

pub const TOOL: Tool = Tool { key: "notes", glyph: '\u{E70B}', name: "Notes et tâches", rows, toggle, command };

const MAX_TASKS: usize = 256;
const MAX_TEXT: usize = 240;
const FILE: &str = "notes.json";
const NOTE_FILE: &str = "notes.txt";

#[derive(Clone, Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct Task {
    /// The day, « 2026-12-18 ».
    pub date: String,
    pub text: String,
    pub done: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct Book {
    tasks: Vec<Task>,
}

/// The day shown; empty for today.
static DAY: Mutex<String> = Mutex::new(String::new());

fn day() -> String {
    let d = DAY.lock().map(|d| d.clone()).unwrap_or_default();
    if d.is_empty() { dates::today() } else { d }
}

fn set_day(d: String) {
    if let Ok(mut day) = DAY.lock() {
        *day = if d == dates::today() { String::new() } else { d };
    }
}

fn note_path() -> std::path::PathBuf {
    tools::data_dir().join(NOTE_FILE)
}

/// The note's first lines that hold text.
fn note_preview(n: usize) -> Vec<String> {
    std::fs::read_to_string(note_path()).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).take(n).map(|l| tools::short(l, 50)).collect()
}

const FIELD: usize = 0;
const PREVIOUS: usize = 1;
const TODAY: usize = 2;
const NEXT: usize = 3;
const CLEAR_DONE: usize = 4;
const OPEN_NOTE: usize = 5;
const EXPORT: usize = 6;
/// Tick a task: this plus its index in the day's list.
const TICK: usize = 100;
const REMOVE: usize = 400;

/// The indexes in `tasks` of day `d`'s tasks.
fn of_day(tasks: &[Task], d: &str) -> Vec<usize> {
    (0..tasks.len()).filter(|&i| tasks[i].date == d).collect()
}

fn rows(base: usize, _: usize) -> Vec<Row> {
    let book: Book = tools::load(FILE);
    let d = day();
    let mut rows = vec![Row::Buttons(vec![
        Button { id: base + PREVIOUS, glyph: '\u{E76B}', primary: false, colour: None },
        Button { id: base + TODAY, glyph: '\u{E8D1}', primary: false, colour: None },
        Button { id: base + NEXT, glyph: '\u{E76C}', primary: false, colour: None },
    ])];
    let title = dates::long_date(&d);
    rows.push(Row::Section(if d == dates::today() { format!("Aujourd'hui · {title}") } else { title }));
    panel::stays_open(base + FIELD);
    rows.push(Row::Input { id: base + FIELD, placeholder: "Nouvelle tâche, puis Entrée".to_string(), value: String::new() });
    let mine = of_day(&book.tasks, &d);
    if mine.is_empty() {
        rows.push(Row::Note("Aucune tâche ce jour".to_string()));
    }
    for (k, &i) in mine.iter().enumerate() {
        let t = &book.tasks[i];
        panel::dismissible(rows.len(), base + REMOVE + k);
        rows.push(Row::Toggle { id: base + TICK + k, glyph: None, text: tools::short(&t.text, 60), on: t.done });
    }
    if mine.iter().any(|&i| book.tasks[i].done) {
        rows.push(Row::Action { id: base + CLEAR_DONE, glyph: Some('\u{E74D}'), text: "Retirer les tâches faites".to_string() });
    }
    if book.tasks.len() >= MAX_TASKS {
        rows.push(Row::Note("256 tâches au plus : retirez-en avant d'en ajouter".to_string()));
    }
    rows.push(Row::Separator);
    rows.push(Row::Section("Note".to_string()));
    let preview = note_preview(3);
    if preview.is_empty() {
        rows.push(Row::Note("Note vide".to_string()));
    }
    rows.extend(preview.into_iter().map(Row::Note));
    rows.push(Row::Command { id: base + OPEN_NOTE, glyph: Some('\u{E70F}'), text: "Écrire dans la note".to_string(), detail: Some("Bloc-notes".to_string()) });
    rows.push(Row::Command { id: base + EXPORT, glyph: Some('\u{EDE1}'), text: "Exporter les notes en texte".to_string(), detail: None });
    rows
}

fn toggle(offset: usize) {
    let mut book: Book = tools::load(FILE);
    let d = day();
    let mine = of_day(&book.tasks, &d);
    match offset {
        FIELD => {
            let text: String = panel::typed().trim().chars().take(MAX_TEXT).collect();
            if text.is_empty() || book.tasks.len() >= MAX_TASKS {
                return;
            }
            book.tasks.push(Task { date: d, text, done: false });
        }
        PREVIOUS => return set_day(dates::add_days(&d, -1)),
        NEXT => return set_day(dates::add_days(&d, 1)),
        TODAY => return set_day(String::new()),
        CLEAR_DONE => {
            let done: Vec<usize> = mine.into_iter().filter(|&i| book.tasks[i].done).collect();
            let mut i = 0;
            book.tasks.retain(|_| {
                i += 1;
                !done.contains(&(i - 1))
            });
        }
        o if (TICK..TICK + MAX_TASKS).contains(&o) => match mine.get(o - TICK) {
            Some(&i) => book.tasks[i].done = !book.tasks[i].done,
            None => return,
        },
        o if (REMOVE..REMOVE + MAX_TASKS).contains(&o) => match mine.get(o - REMOVE) {
            Some(&i) => {
                book.tasks.remove(i);
            }
            None => return,
        },
        _ => return,
    }
    tools::save(FILE, &book);
}

fn command(_: HWND, offset: usize) {
    match offset {
        OPEN_NOTE => {
            let path = note_path();
            if !path.exists() {
                let _ = std::fs::write(&path, "");
            }
            let _ = std::process::Command::new("notepad.exe").arg(&path).spawn();
        }
        EXPORT => {
            let book: Book = tools::load(FILE);
            let note = std::fs::read_to_string(note_path()).unwrap_or_default();
            let path = tools::data_dir().join("notes-export.txt");
            if std::fs::write(&path, export(&book.tasks, &note)).is_ok() {
                crate::shelf::reveal(&path);
            }
        }
        _ => {}
    }
}

/// The text export: « Holmlet Notes 1 », a line per task (`[x]` or `[ ]`, the date, the text),
/// then an empty line and the note.
pub fn export(tasks: &[Task], note: &str) -> String {
    let mut out = String::from("Holmlet Notes 1\n");
    let mut sorted: Vec<&Task> = tasks.iter().collect();
    sorted.sort_by(|a, b| a.date.cmp(&b.date));
    for t in sorted {
        out.push_str(&format!("[{}] {} {}\n", if t.done { "x" } else { " " }, t.date, t.text.replace('\n', " ")));
    }
    out.push('\n');
    out.push_str(&note.replace("\r\n", "\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_export_has_holmlets_form() {
        let tasks = vec![
            Task { date: "2026-12-19".into(), text: "Deux".into(), done: false },
            Task { date: "2026-12-18".into(), text: "Un".into(), done: true },
        ];
        let text = export(&tasks, "Ligne\r\nSuite");
        assert_eq!(text, "Holmlet Notes 1\n[x] 2026-12-18 Un\n[ ] 2026-12-19 Deux\n\nLigne\nSuite");
    }

    #[test]
    fn days_pick_their_tasks() {
        let tasks = vec![Task { date: "a".into(), ..Default::default() }, Task { date: "b".into(), ..Default::default() }, Task { date: "a".into(), ..Default::default() }];
        assert_eq!(of_day(&tasks, "a"), vec![0, 2]);
    }
}
