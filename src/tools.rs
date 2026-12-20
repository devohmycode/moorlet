//! The Tools item of the bar: a panel leading to Moorlet's small tools (the file shelf, notes,
//! the clipboard's history, the calculator…), with the long operations running now.
//!
//! Each tool lives in its own module and describes itself with a `Tool`: its page's lines, what
//! its switches do while the panel stays open, and what its commands do once it has closed. Tool
//! `i` gets page `i + 1` of the panel and the commands from `base(i)` up to `base(i) + SPAN`.

use crate::activities;
use crate::panel::{Page, Row};
use windows::Win32::Foundation::HWND;

/// A wrench, on the bar.
pub const GLYPH: char = '\u{E90F}';
/// While an operation runs.
pub const BUSY: char = '\u{E895}';

/// A tool of the panel.
pub struct Tool {
    /// Its key, for opening it directly (the quick actions).
    pub key: &'static str,
    pub glyph: char,
    pub name: &'static str,
    /// What its page `sub` shows (0: its main page; others: pages it opens with `sub_page`);
    /// `base` is the first of its commands.
    pub rows: fn(base: usize, sub: usize) -> Vec<Row>,
    /// A switch, an action or a field's Enter (see `panel::stays_open`): the panel stays open.
    /// `offset` is the command less `base`.
    pub toggle: fn(offset: usize),
    /// A command picked: the panel has closed. It may open the tool again (`open`).
    pub command: fn(hwnd: HWND, offset: usize),
}

/// How many commands each tool has at most.
pub const SPAN: usize = 1000;
const FIRST: usize = 20_000;

/// The first command of tool `i`.
pub fn base(i: usize) -> usize {
    FIRST + i * SPAN
}

/// The panel's page for page `sub` (1 to 9) of the tool whose commands start at `base`.
pub fn sub_page(base: usize, sub: usize) -> usize {
    SUB_PAGES + (base - FIRST) / SPAN * 10 + sub
}

/// Tools' own pages: this plus ten per tool.
const SUB_PAGES: usize = 100;

/// The tools, in the panel's order.
pub fn all() -> &'static [&'static Tool] {
    &[
        &crate::shelf::TOOL,
        &crate::search::TOOL,
        &crate::notes::TOOL,
        &crate::snippets::TOOL,
        &crate::calculator::TOOL,
        &crate::translate::TOOL,
        &crate::feeds::TOOL,
        &crate::mail::TOOL,
        &crate::breaks::TOOL,
        &crate::theme::TOOL,
    ]
}

/// The tool a command belongs to, and the command's offset in it.
fn owner(id: usize) -> Option<(&'static Tool, usize)> {
    let i = id.checked_sub(FIRST)? / SPAN;
    all().get(i).map(|t| (*t, id - base(i)))
}

/// An operation: cancel it (this plus its index in the list shown).
const CANCEL: usize = 19_000;
/// Forget the operations that have ended.
const CLEAR: usize = 18_999;

/// The hub: the tools, then the operations.
fn hub() -> Vec<Row> {
    let mut rows = vec![Row::Section("Outils".to_string())];
    for (i, t) in all().iter().enumerate() {
        rows.push(Row::Page { page: i + 1, glyph: Some(t.glyph), text: t.name.to_string() });
    }
    let running = activities::list();
    if !running.is_empty() {
        rows.push(Row::Separator);
        rows.push(Row::Section("Activités".to_string()));
        for (i, a) in running.iter().take(8).enumerate() {
            let state = match a.state {
                activities::State::Running => match a.progress {
                    Some(p) => format!("{} %", (p * 100.0).round()),
                    None => "En cours".to_string(),
                },
                activities::State::Done => "Terminée".to_string(),
                activities::State::Failed => "Échec".to_string(),
                activities::State::Cancelled => "Annulée".to_string(),
            };
            let detail = if a.detail.is_empty() { a.source.clone() } else { format!("{} · {}", a.source, a.detail) };
            rows.push(Row::Meter { label: a.label.clone(), value: state, fraction: a.progress.unwrap_or(0.0), colour: None, detail: Some(detail) });
            if a.state == activities::State::Running && a.cancellable {
                rows.push(Row::Action { id: CANCEL + i, glyph: Some('\u{E711}'), text: format!("Annuler « {} »", a.label) });
            }
        }
        if running.iter().any(|a| a.state != activities::State::Running) {
            rows.push(Row::Action { id: CLEAR, glyph: Some('\u{E74D}'), text: "Effacer les activités terminées".to_string() });
        }
    }
    rows
}

/// The Tools panel under its item, on its hub.
pub fn menu(hwnd: HWND) {
    show(hwnd, None);
}

/// Opens tool `key` directly (the quick actions, a file dropped on the item).
pub fn open(hwnd: HWND, key: &str) {
    if let Some(i) = all().iter().position(|t| t.key == key) {
        show(hwnd, Some(i));
    }
}

fn show(hwnd: HWND, start: Option<usize>) {
    // The operations shown, for their Cancel lines.
    let shown = std::cell::RefCell::new(Vec::<u64>::new());
    let mut build = |p: usize| -> Page {
        let p = match (p, start) {
            (0, Some(i)) => i + 1,
            (p, _) => p,
        };
        let (tool, sub) = if p >= SUB_PAGES { ((p - SUB_PAGES) / 10 + 1, (p - SUB_PAGES) % 10) } else { (p, 0) };
        match tool.checked_sub(1).and_then(|i| all().get(i).map(|t| (i, t))) {
            Some((i, t)) => Page { title: Some(t.name.to_string()), rows: (t.rows)(base(i), sub) },
            None => {
                *shown.borrow_mut() = activities::list().iter().take(8).map(|a| a.id).collect();
                Page { title: None, rows: hub() }
            }
        }
    };
    let mut toggle = |id: usize| {
        if id == CLEAR {
            activities::clear_ended();
        } else if (CANCEL..CANCEL + 8).contains(&id) {
            if let Some(&a) = shown.borrow().get(id - CANCEL) {
                activities::cancel(a);
            }
        } else if let Some((t, offset)) = owner(id) {
            (t.toggle)(offset);
        }
        crate::refresh_bar(true);
    };
    let picked = crate::bar_panel(hwnd, crate::bar::Item::Tools, &mut build, &mut toggle);
    if let Some((t, offset)) = owner(picked) {
        (t.command)(hwnd, offset);
    }
}

/// What the Tools item shows: its glyph (busy while an operation runs) and a count for its badge
/// (unread mail).
pub fn status() -> (char, u32) {
    let glyph = if activities::busy() { BUSY } else { GLYPH };
    (glyph, crate::mail::unread())
}

/// Cuts `text` to `max` characters, with an ellipsis.
pub fn short(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() > max { text.chars().take(max - 1).chain(std::iter::once('…')).collect() } else { text.to_string() }
}

/// Puts `text` on the clipboard.
pub fn copy_text(text: &str) {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let at = GlobalLock(memory) as *mut u16;
            if !at.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), at, wide.len());
                let _ = GlobalUnlock(memory);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Moorlet's own folder, `%APPDATA%\moorlet`, made if missing.
pub fn data_dir() -> std::path::PathBuf {
    let dir = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_default().join("moorlet");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Reads `name` from Moorlet's folder as JSON; the default when missing or unreadable.
pub fn load<T: serde::de::DeserializeOwned + Default>(name: &str) -> T {
    std::fs::read_to_string(data_dir().join(name)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Writes `value` to `name` in Moorlet's folder as JSON, through a temporary file.
pub fn save<T: serde::Serialize>(name: &str, value: &T) {
    let path = data_dir().join(name);
    let temp = path.with_extension("tmp");
    if let Ok(text) = serde_json::to_string_pretty(value)
        && std::fs::write(&temp, text).is_ok()
    {
        let _ = std::fs::rename(&temp, &path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_find_their_tool() {
        let (t, offset) = owner(base(2) + 7).unwrap();
        assert_eq!(t.key, all()[2].key);
        assert_eq!(offset, 7);
        assert!(owner(base(all().len())).is_none());
        assert!(owner(CANCEL).is_none());
    }
}
