//! The file shelf: files and folders dropped on the bar wait here, for an hour, to be copied
//! elsewhere (pasted in the Explorer), compressed, converted or shared on the local network.
//! Only their paths are kept, in memory: removing one, emptying the shelf or quitting Moorlet
//! leaves the files themselves as they are.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::panel::{self, Row};
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;

pub const TOOL: Tool = Tool { key: "shelf", glyph: '\u{E7B8}', name: "Plateau de fichiers", rows, toggle, command };

/// At most this many paths.
const MAX: usize = 64;
/// How long a path stays.
const KEEP: Duration = Duration::from_secs(60 * 60);

struct Item {
    path: PathBuf,
    added: Instant,
    checked: bool,
}

static ITEMS: Mutex<Vec<Item>> = Mutex::new(Vec::new());
/// A word on the last action (« Copié », an error), shown under the actions.
static NOTE: Mutex<String> = Mutex::new(String::new());

fn note(text: &str) {
    if let Ok(mut n) = NOTE.lock() {
        *n = text.to_string();
    }
}

/// Puts `paths` on the shelf (those already there move to the top), checked.
pub fn add(paths: &[String]) {
    if let Ok(mut items) = ITEMS.lock() {
        for p in paths {
            let path = PathBuf::from(p);
            items.retain(|i| i.path != path);
            items.insert(0, Item { path, added: Instant::now(), checked: true });
        }
        items.truncate(MAX);
    }
    note("");
}

/// The paths on the shelf, newest first, with whether each is checked; the expired go.
fn list() -> Vec<(PathBuf, bool)> {
    ITEMS
        .lock()
        .map(|mut items| {
            items.retain(|i| i.added.elapsed() < KEEP);
            items.iter().map(|i| (i.path.clone(), i.checked)).collect()
        })
        .unwrap_or_default()
}

/// The checked paths that still exist.
pub fn checked() -> Vec<PathBuf> {
    list().into_iter().filter(|(p, c)| *c && p.exists()).map(|(p, _)| p).collect()
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

// The commands, as offsets.
/// Check or uncheck an item: this plus its index.
const ITEM: usize = 0;
/// Remove one item: this plus its index.
const REMOVE_ONE: usize = 100;
/// Show one in the Explorer: this plus its index.
const REVEAL_ONE: usize = 200;
const COPY: usize = 300;
const REVEAL: usize = 301;
const ZIP: usize = 302;
const EXTRACT: usize = 303;
const SHARE: usize = 304;
const REMOVE: usize = 305;
const CLEAR: usize = 306;
const ALL: usize = 307;
const STOP_SHARE: usize = 308;
/// Convert to a format: this plus its index in `convert::FORMATS`.
const CONVERT: usize = 400;
const PAGE_CONVERT: usize = 1;

fn rows(base: usize, sub: usize) -> Vec<Row> {
    let items = list();
    let picked: Vec<PathBuf> = items.iter().filter(|(p, c)| *c && p.exists()).map(|(p, _)| p.clone()).collect();
    if sub == PAGE_CONVERT {
        let mut rows = vec![Row::Section("Convertir les éléments cochés".to_string())];
        let formats = crate::convert::formats_for(&picked);
        if formats.is_empty() {
            rows.push(Row::Note("Cochez des images, des sons ou des vidéos".to_string()));
            if !crate::convert::ffmpeg_found() {
                rows.push(Row::Note("Sons et vidéos : installez FFmpeg".to_string()));
            }
        }
        for (i, f) in crate::convert::FORMATS.iter().enumerate() {
            if formats.contains(&i) {
                rows.push(Row::Action { id: base + CONVERT + i, glyph: Some('\u{E8AB}'), text: format!("En {}", f.name) });
            }
        }
        rows.push(Row::Note("Le résultat est écrit à côté de l'original".to_string()));
        return rows;
    }
    let mut rows = Vec::new();
    if items.is_empty() {
        rows.push(Row::Note("Déposez des fichiers ou des dossiers sur la barre".to_string()));
        rows.push(Row::Note("Ils restent ici une heure, sans être déplacés".to_string()));
        return rows;
    }
    rows.push(Row::Section(format!("{} élément{}", items.len(), if items.len() > 1 { "s" } else { "" })));
    for (i, (path, on)) in items.iter().enumerate() {
        let missing = !path.exists();
        let glyph = if path.is_dir() { '\u{E8B7}' } else { '\u{E8A5}' };
        let text = if missing { format!("{} (introuvable)", tools::short(&name_of(path), 40)) } else { tools::short(&name_of(path), 48) };
        panel::menu_choice(rows.len(), base + REVEAL_ONE + i, '\u{EC50}', "Afficher dans l'Explorateur");
        panel::menu_choice(rows.len(), base + REMOVE_ONE + i, '\u{E711}', "Retirer du plateau");
        rows.push(Row::Toggle { id: base + ITEM + i, glyph: Some(glyph), text, on: *on });
    }
    rows.push(Row::Separator);
    let n = picked.len();
    if n == 0 {
        rows.push(Row::Action { id: base + ALL, glyph: Some('\u{E8B3}'), text: "Tout cocher".to_string() });
    } else {
        rows.push(Row::Action { id: base + COPY, glyph: Some('\u{E8C8}'), text: format!("Copier ({n}) · à coller dans l'Explorateur") });
        rows.push(Row::Command { id: base + REVEAL, glyph: Some('\u{EC50}'), text: "Afficher dans l'Explorateur".to_string(), detail: None });
        rows.push(Row::Action { id: base + ZIP, glyph: Some('\u{F012}'), text: format!("Compresser en ZIP ({n})") });
        if picked.iter().any(|p| crate::archive::is_zip(p)) {
            rows.push(Row::Action { id: base + EXTRACT, glyph: Some('\u{E8B7}'), text: "Extraire les ZIP cochés".to_string() });
        }
        rows.push(Row::Page { page: tools::sub_page(base, PAGE_CONVERT), glyph: Some('\u{E8AB}'), text: "Convertir…".to_string() });
        if n == 1 && picked[0].is_file() {
            rows.push(Row::Action { id: base + SHARE, glyph: Some('\u{E72D}'), text: "Partager sur le réseau local".to_string() });
        }
        rows.push(Row::Action { id: base + REMOVE, glyph: Some('\u{E711}'), text: format!("Retirer du plateau ({n})") });
    }
    rows.push(Row::Action { id: base + CLEAR, glyph: Some('\u{E74D}'), text: "Vider le plateau".to_string() });
    if let Some(link) = crate::share::link() {
        rows.push(Row::Separator);
        rows.push(Row::Section("Partage en cours".to_string()));
        rows.push(Row::Note(link));
        rows.push(Row::Note("Lien copié · une seule fois, 10 minutes".to_string()));
        rows.push(Row::Action { id: base + STOP_SHARE, glyph: Some('\u{E71A}'), text: "Arrêter le partage".to_string() });
    }
    // The tools' operations started from here.
    for a in crate::activities::list().into_iter().filter(|a| matches!(a.source.as_str(), "Compression" | "Conversion" | "Partage")).take(3) {
        let value = match a.state {
            crate::activities::State::Running => a.progress.map_or("En cours".to_string(), |p| format!("{} %", (p * 100.0).round())),
            crate::activities::State::Done => "Terminé".to_string(),
            crate::activities::State::Failed => "Échec".to_string(),
            crate::activities::State::Cancelled => "Annulé".to_string(),
        };
        rows.push(Row::Meter { label: a.label, value, fraction: a.progress.unwrap_or(0.0), colour: None, detail: (!a.detail.is_empty()).then_some(a.detail) });
    }
    let said = NOTE.lock().map(|n| n.clone()).unwrap_or_default();
    if !said.is_empty() {
        rows.push(Row::Note(said));
    }
    rows
}

fn toggle(offset: usize) {
    let items = list();
    match offset {
        o if (ITEM..ITEM + MAX).contains(&o) => {
            if let Ok(mut all) = ITEMS.lock()
                && let Some(i) = all.get_mut(o - ITEM)
            {
                i.checked = !i.checked;
            }
        }
        o if (REMOVE_ONE..REMOVE_ONE + MAX).contains(&o) => {
            if let Some((path, _)) = items.get(o - REMOVE_ONE)
                && let Ok(mut all) = ITEMS.lock()
            {
                all.retain(|i| &i.path != path);
            }
        }
        o if (REVEAL_ONE..REVEAL_ONE + MAX).contains(&o) => {
            if let Some((path, _)) = items.get(o - REVEAL_ONE) {
                reveal(path);
            }
        }
        ALL => {
            if let Ok(mut all) = ITEMS.lock() {
                all.iter_mut().for_each(|i| i.checked = true);
            }
        }
        COPY => {
            let picked = checked();
            note(if copy_files(&picked) { "Copié : collez dans un dossier de l'Explorateur (Ctrl + V)" } else { "La copie n'a pas abouti" });
        }
        ZIP => crate::archive::zip(checked()),
        EXTRACT => {
            for p in checked().into_iter().filter(|p| crate::archive::is_zip(p)) {
                crate::archive::extract(p);
            }
        }
        SHARE => {
            if let Some(p) = checked().first() {
                match crate::share::start(p) {
                    Ok(link) => {
                        tools::copy_text(&link);
                        note("");
                    }
                    Err(e) => note(&e),
                }
            }
        }
        STOP_SHARE => crate::share::stop(),
        REMOVE => {
            if let Ok(mut all) = ITEMS.lock() {
                all.retain(|i| !i.checked);
            }
        }
        CLEAR => {
            if let Ok(mut all) = ITEMS.lock() {
                all.clear();
            }
            note("");
        }
        o if (CONVERT..CONVERT + crate::convert::FORMATS.len()).contains(&o) => {
            crate::convert::convert(checked(), o - CONVERT);
        }
        _ => {}
    }
}

fn command(_: HWND, offset: usize) {
    if offset == REVEAL
        && let Some(first) = checked().first()
    {
        reveal(first);
    }
}

/// Opens the Explorer on `path`'s folder with it selected.
pub fn reveal(path: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", path.display())).spawn();
}

/// Puts `paths` on the clipboard as files to copy, as the Explorer's Copy does.
pub fn copy_files(paths: &[PathBuf]) -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::UI::Shell::DROPFILES;
    if paths.is_empty() {
        return false;
    }
    // DROPFILES, then each path in UTF-16 ending with a zero, then one more zero.
    let mut names: Vec<u16> = Vec::new();
    for p in paths {
        names.extend(p.as_os_str().to_string_lossy().encode_utf16());
        names.push(0);
    }
    names.push(0);
    let header = size_of::<DROPFILES>();
    unsafe {
        let global = |bytes: &[u8]| -> Option<HANDLE> {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
            let at = GlobalLock(memory) as *mut u8;
            if at.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
            let _ = GlobalUnlock(memory);
            Some(HANDLE(memory.0))
        };
        let drop = DROPFILES { pFiles: header as u32, fWide: true.into(), ..Default::default() };
        let mut bytes = std::slice::from_raw_parts(&drop as *const DROPFILES as *const u8, header).to_vec();
        bytes.extend(names.iter().flat_map(|u| u.to_le_bytes()));
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        const CF_HDROP: u32 = 15;
        let ok = global(&bytes).is_some_and(|h| SetClipboardData(CF_HDROP, Some(h)).is_ok());
        // « Copy », not « move », for the Explorer's Paste.
        let effect = RegisterClipboardFormatW(windows::core::w!("Preferred DropEffect"));
        if let Some(h) = global(&1u32.to_le_bytes()) {
            let _ = SetClipboardData(effect, Some(h));
        }
        let _ = CloseClipboard();
        ok
    }
}

/// A path next to `beside` named `stem` + `extension` that does not exist yet (« nom (2).zip »).
pub fn free_path(folder: &Path, stem: &str, extension: &str) -> PathBuf {
    let dot = if extension.is_empty() { String::new() } else { format!(".{extension}") };
    let first = folder.join(format!("{stem}{dot}"));
    if !first.exists() {
        return first;
    }
    (2..10_000).map(|n| folder.join(format!("{stem} ({n}){dot}"))).find(|p| !p.exists()).unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_paths_do_not_overwrite() {
        let dir = std::env::temp_dir().join(format!("moorlet-shelf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = free_path(&dir, "a", "zip");
        assert_eq!(first, dir.join("a.zip"));
        std::fs::write(&first, b"x").unwrap();
        assert_eq!(free_path(&dir, "a", "zip"), dir.join("a (2).zip"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
