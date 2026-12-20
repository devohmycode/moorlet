//! Snippets: a library of texts to paste (addresses, replies, commands), kept in
//! `%APPDATA%\moorlet\snippets.json`. The field filters them by title, category, keywords and text
//! as one types; a click copies one. Enter with « titre : texte » adds one; the library can also
//! be edited by hand in Notepad.

use serde::{Deserialize, Serialize};

use crate::panel::{self, Row};
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;

pub const TOOL: Tool = Tool { key: "snippets", glyph: '\u{E8C8}', name: "Snippets", rows, toggle, command };

const FILE: &str = "snippets.json";
const MAX: usize = 500;
const MAX_TEXT: usize = 16 * 1024;
const SHOWN: usize = 15;

#[derive(Clone, Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct Snippet {
    pub title: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub text: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Library {
    snippets: Vec<Snippet>,
}

/// The snippets matching every word of `query`, by their index.
pub fn filter(all: &[Snippet], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    (0..all.len())
        .filter(|&i| {
            let s = &all[i];
            let hay = format!("{} {} {} {}", s.title, s.category, s.keywords.join(" "), s.text).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// « titre : texte » as a new snippet.
pub fn parse_new(input: &str) -> Option<Snippet> {
    let (title, text) = input.split_once(" : ").or_else(|| input.split_once(": "))?;
    let (title, text) = (title.trim(), text.trim());
    (!title.is_empty() && !text.is_empty()).then(|| Snippet { title: title.to_string(), text: text.chars().take(MAX_TEXT).collect(), ..Default::default() })
}

const FIELD: usize = 0;
const EDIT: usize = 1;
/// Copy a snippet: this plus its index in the library.
const COPY: usize = 100;
const REMOVE: usize = 600;

static SAID: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn say(text: &str) {
    if let Ok(mut s) = SAID.lock() {
        *s = text.to_string();
    }
}

fn rows(base: usize, _: usize) -> Vec<Row> {
    let library: Library = tools::load(FILE);
    let query = panel::typed();
    panel::stays_open(base + FIELD);
    panel::live(base + FIELD);
    let mut rows = vec![Row::Input { id: base + FIELD, placeholder: "Chercher, ou « titre : texte » pour ajouter".to_string(), value: query.clone() }];
    let found = filter(&library.snippets, &query);
    if library.snippets.is_empty() {
        rows.push(Row::Note("Bibliothèque vide : tapez « titre : texte » puis Entrée".to_string()));
    } else if found.is_empty() {
        rows.push(Row::Note("Aucun snippet ne correspond".to_string()));
    }
    for &i in found.iter().take(SHOWN) {
        let s = &library.snippets[i];
        panel::dismissible(rows.len(), base + REMOVE + i);
        let detail = if s.category.is_empty() { tools::short(&s.text.replace('\n', " "), 22) } else { s.category.clone() };
        rows.push(Row::Action { id: base + COPY + i, glyph: Some('\u{E8C8}'), text: format!("{} · {}", tools::short(&s.title, 30), detail) });
    }
    if found.len() > SHOWN {
        rows.push(Row::Note(format!("{} autres : précisez la recherche", found.len() - SHOWN)));
    }
    let said = SAID.lock().map(|s| s.clone()).unwrap_or_default();
    if !said.is_empty() {
        rows.push(Row::Note(said));
    }
    rows.push(Row::Command { id: base + EDIT, glyph: Some('\u{E70F}'), text: "Modifier la bibliothèque".to_string(), detail: Some("Bloc-notes".to_string()) });
    rows
}

fn toggle(offset: usize) {
    let mut library: Library = tools::load(FILE);
    match offset {
        FIELD => {
            let input = panel::typed();
            if let Some(new) = parse_new(&input) {
                if library.snippets.len() >= MAX {
                    return say("500 snippets au plus");
                }
                say(&format!("« {} » ajouté", new.title));
                library.snippets.push(new);
                tools::save(FILE, &library);
            } else if let Some(&i) = filter(&library.snippets, &input).first() {
                // Enter on a search copies the first result.
                tools::copy_text(&library.snippets[i].text);
                say(&format!("« {} » copié", library.snippets[i].title));
            }
        }
        o if (COPY..COPY + MAX).contains(&o) => {
            if let Some(s) = library.snippets.get(o - COPY) {
                tools::copy_text(&s.text);
                say(&format!("« {} » copié", s.title));
            }
        }
        o if (REMOVE..REMOVE + MAX).contains(&o) && o - REMOVE < library.snippets.len() => {
            let gone = library.snippets.remove(o - REMOVE);
            say(&format!("« {} » retiré", gone.title));
            tools::save(FILE, &library);
        }
        _ => {}
    }
}

fn command(_: HWND, offset: usize) {
    if offset == EDIT {
        let path = tools::data_dir().join(FILE);
        if !path.exists() {
            tools::save(FILE, &Library::default());
        }
        let _ = std::process::Command::new("notepad.exe").arg(&path).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_are_found_and_added() {
        let all = vec![
            Snippet { title: "Adresse".into(), category: "Perso".into(), keywords: vec!["domicile".into()], text: "1 rue X".into() },
            Snippet { title: "Signature".into(), text: "Cordialement".into(), ..Default::default() },
        ];
        assert_eq!(filter(&all, "domicile"), vec![0]);
        assert_eq!(filter(&all, ""), vec![0, 1]);
        assert_eq!(filter(&all, "cordial"), vec![1]);
        assert_eq!(parse_new("Merci : Merci beaucoup !").unwrap().text, "Merci beaucoup !");
        assert!(parse_new("sans séparateur").is_none());
    }
}
