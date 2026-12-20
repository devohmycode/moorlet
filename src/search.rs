//! Finds files and folders by name in the account's own folders (Desktop, Documents, Downloads,
//! Pictures, Music, Videos), in the background. The walk skips links and junctions, and stops at
//! eight levels, 20 000 entries looked at, 200 results or three seconds.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::panel::{self, Row};
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};

pub const TOOL: Tool = Tool { key: "search", glyph: '\u{E721}', name: "Recherche de fichiers", rows, toggle, command };

const DEPTH: usize = 8;
const LOOKED: usize = 20_000;
const FOUND: usize = 200;
const TIME: Duration = Duration::from_secs(3);
/// Results shown in the panel.
const SHOWN: usize = 30;

#[derive(Default)]
struct Search {
    query: String,
    running: bool,
    results: Vec<PathBuf>,
    /// Why it stopped early, if it did.
    cut: Option<&'static str>,
}

static STATE: Mutex<Option<Search>> = Mutex::new(None);

/// The folders searched.
pub fn folders() -> Vec<PathBuf> {
    [FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures, FOLDERID_Music, FOLDERID_Videos]
        .iter()
        .filter_map(|id| unsafe {
            let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let path = p.to_string().ok();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
            path.map(PathBuf::from)
        })
        .collect()
}

/// Whether `name` holds every word of `query` (lower case).
fn matches(name: &str, words: &[String]) -> bool {
    let name = name.to_lowercase();
    words.iter().all(|w| name.contains(w.as_str()))
}

/// Walks `roots` for names matching `query`; the results and why it stopped early.
pub fn find(roots: &[PathBuf], query: &str) -> (Vec<PathBuf>, Option<&'static str>) {
    use std::os::windows::fs::MetadataExt;
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return (Vec::new(), None);
    }
    let start = Instant::now();
    let mut found = Vec::new();
    let mut looked = 0usize;
    // Breadth first, so that the folders near the top come first.
    let mut queue: std::collections::VecDeque<(PathBuf, usize)> = roots.iter().map(|r| (r.clone(), 0)).collect();
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            looked += 1;
            if looked > LOOKED {
                return (found, Some("20 000 éléments parcourus"));
            }
            if start.elapsed() > TIME {
                return (found, Some("trois secondes écoulées"));
            }
            let Ok(meta) = entry.metadata() else { continue };
            // Junctions and links are not followed (FILE_ATTRIBUTE_REPARSE_POINT).
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if matches(&name, &words) {
                found.push(entry.path());
                if found.len() >= FOUND {
                    return (found, Some("200 résultats"));
                }
            }
            if meta.is_dir() && depth + 1 < DEPTH {
                queue.push_back((entry.path(), depth + 1));
            }
        }
    }
    (found, None)
}

/// Starts searching for `query` in the background.
fn start(query: String) {
    if let Ok(mut s) = STATE.lock() {
        *s = Some(Search { query: query.clone(), running: true, ..Default::default() });
    }
    std::thread::spawn(move || {
        let (results, cut) = find(&folders(), &query);
        if let Ok(mut s) = STATE.lock()
            && let Some(s) = s.as_mut()
            && s.query == query
        {
            s.results = results;
            s.cut = cut;
            s.running = false;
        }
    });
}

const FIELD: usize = 0;
/// Open a result: this plus its index.
const OPEN: usize = 100;
const REVEAL: usize = 200;
const SHELVE: usize = 300;

fn results() -> Vec<PathBuf> {
    STATE.lock().ok().and_then(|s| s.as_ref().map(|s| s.results.clone())).unwrap_or_default()
}

fn rows(base: usize, _: usize) -> Vec<Row> {
    let (query, running, results, cut) = STATE
        .lock()
        .ok()
        .and_then(|s| s.as_ref().map(|s| (s.query.clone(), s.running, s.results.clone(), s.cut)))
        .unwrap_or((String::new(), false, Vec::new(), None));
    panel::stays_open(base + FIELD);
    let mut rows = vec![Row::Input { id: base + FIELD, placeholder: "Nom de fichier, puis Entrée".to_string(), value: String::new() }];
    if query.is_empty() {
        rows.push(Row::Note("Bureau, Documents, Téléchargements, Images, Musique, Vidéos".to_string()));
        return rows;
    }
    if running {
        rows.push(Row::Note(format!("Recherche de « {query} »…")));
        return rows;
    }
    rows.push(Row::Section(match results.len() {
        0 => format!("Rien pour « {query} »"),
        1 => format!("1 résultat pour « {query} »"),
        n => format!("{n} résultats pour « {query} »"),
    }));
    for (i, path) in results.iter().take(SHOWN).enumerate() {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = path.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
        let glyph = if path.is_dir() { '\u{E8B7}' } else { '\u{E8A5}' };
        panel::menu_choice(rows.len(), base + REVEAL + i, '\u{EC50}', "Afficher dans l'Explorateur");
        panel::menu_choice(rows.len(), base + SHELVE + i, '\u{E7B8}', "Ajouter au plateau");
        rows.push(Row::Command { id: base + OPEN + i, glyph: Some(glyph), text: tools::short(&name, 44), detail: folder.map(|f| tools::short(&f, 18)) });
    }
    if results.len() > SHOWN {
        rows.push(Row::Note(format!("{} autres : précisez la recherche", results.len() - SHOWN)));
    }
    if let Some(cut) = cut {
        rows.push(Row::Note(format!("Recherche arrêtée : {cut}")));
    }
    rows.push(Row::Note("Clic droit : afficher, ajouter au plateau".to_string()));
    rows
}

fn toggle(offset: usize) {
    let results = results();
    match offset {
        FIELD => {
            let query = panel::typed().trim().to_string();
            if !query.is_empty() {
                start(query);
            }
        }
        o if (REVEAL..REVEAL + SHOWN).contains(&o) => {
            if let Some(p) = results.get(o - REVEAL) {
                crate::shelf::reveal(p);
            }
        }
        o if (SHELVE..SHELVE + SHOWN).contains(&o) => {
            if let Some(p) = results.get(o - SHELVE) {
                crate::shelf::add(&[p.to_string_lossy().into_owned()]);
            }
        }
        _ => {}
    }
}

fn command(_: HWND, offset: usize) {
    if (OPEN..OPEN + SHOWN).contains(&offset)
        && let Some(p) = results().get(offset - OPEN)
    {
        crate::launch(&p.to_string_lossy());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_every_word() {
        let words = vec!["rapport".to_string(), "2026".to_string()];
        assert!(matches("Rapport annuel 2026.pdf", &words));
        assert!(!matches("Rapport annuel 2025.pdf", &words));
    }

    #[test]
    fn a_walk_finds_a_file() {
        let dir = std::env::temp_dir().join(format!("moorlet-search-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a").join("b")).unwrap();
        std::fs::write(dir.join("a").join("b").join("Facture Mars.pdf"), b"x").unwrap();
        let (found, cut) = find(std::slice::from_ref(&dir), "facture mars");
        assert_eq!(found.len(), 1);
        assert!(cut.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
