//! A history of the texts copied, filtered as one types, in a panel opened by a shortcut.
//!
//! The last texts copied (Unicode text only) are kept in memory. A text can be pinned: pinned texts
//! stay at the top and are the only ones written to disk, in `%APPDATA%\moorlet\clipboard.json`.
//! A copy that the application making it marks as private (password managers do) is never read.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, POINT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, IsWindow, SetForegroundWindow};
use windows::core::w;

use crate::panel::{self, Anchor, Page, Row};

/// How many texts copied are kept, besides those pinned.
const KEPT: usize = 20;
/// How many texts can be pinned.
const PINNED_MAX: usize = 50;
/// The longest text kept, in UTF-16 units (about 100 KB): longer copies are skipped.
const LONGEST: usize = 50_000;

/// The panel's search field, and the first command of each kind of line (an item picked, a pin
/// toggled, an item removed). Each range holds at most `KEPT + PINNED_MAX` lines.
const SEARCH: usize = 1;
const ITEM: usize = 1_000;
const PIN: usize = 2_000;
const REMOVE: usize = 3_000;

/// The texts copied: those pinned, in the order pinned, then the recent ones, newest first.
#[derive(Debug, Default, PartialEq)]
pub struct History {
    pinned: Vec<String>,
    recent: Vec<String>,
}

/// What is kept on disk: the pinned texts only.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    pinned: Vec<String>,
}

impl History {
    const fn new() -> History {
        History { pinned: Vec::new(), recent: Vec::new() }
    }

    /// Puts `text` at the head of the recent texts. Returns whether the history changed.
    fn add(&mut self, text: String) -> bool {
        if text.trim().is_empty() || text.encode_utf16().count() > LONGEST || self.is_pinned(&text) {
            return false;
        }
        self.recent.retain(|t| *t != text);
        self.recent.insert(0, text);
        self.recent.truncate(KEPT);
        true
    }

    /// Pins `text`. Refused when too many texts are pinned already.
    fn pin(&mut self, text: &str) -> bool {
        if self.pinned.len() >= PINNED_MAX && !self.is_pinned(text) {
            return false;
        }
        self.recent.retain(|t| t != text);
        if !self.is_pinned(text) {
            self.pinned.push(text.to_string());
        }
        true
    }

    /// Takes `text` out of the pinned texts and puts it at the head of the recent ones.
    fn unpin(&mut self, text: &str) {
        if self.is_pinned(text) {
            self.pinned.retain(|t| t != text);
            self.add(text.to_string());
        }
    }

    /// Forgets `text`, pinned or not.
    fn remove(&mut self, text: &str) {
        self.pinned.retain(|t| t != text);
        self.recent.retain(|t| t != text);
    }

    fn is_pinned(&self, text: &str) -> bool {
        self.pinned.iter().any(|t| t == text)
    }

    /// The texts matching `query` (without case or accents), the pinned first, each with whether
    /// it is pinned. An empty query matches all.
    fn matching(&self, query: &str) -> Vec<(String, bool)> {
        let query = crate::launcher::fold(query.trim());
        let pinned = self.pinned.iter().map(|t| (t, true));
        let recent = self.recent.iter().map(|t| (t, false));
        pinned.chain(recent).filter(|(t, _)| query.is_empty() || crate::launcher::fold(t).contains(&query)).map(|(t, p)| (t.clone(), p)).collect()
    }

    /// The file's text: the pinned texts.
    fn to_json(&self) -> String {
        serde_json::to_string_pretty(&Saved { pinned: self.pinned.clone() }).unwrap_or_default()
    }

    /// The history a file's text holds: its pinned texts, and no recent one. An unreadable text
    /// gives an empty history.
    fn from_json(text: &str) -> History {
        let saved: Saved = serde_json::from_str(text).unwrap_or_default();
        let mut pinned: Vec<String> = Vec::new();
        for t in saved.pinned {
            if pinned.len() < PINNED_MAX && t.encode_utf16().count() <= LONGEST && !pinned.contains(&t) {
                pinned.push(t);
            }
        }
        History { pinned, recent: Vec::new() }
    }
}

/// `text` on one line: each run of blanks is one space, cut to 80 characters.
fn preview(text: &str) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 80 {
        let mut cut: String = one.chars().take(80).collect();
        cut.push('…');
        cut
    } else {
        one
    }
}

/// How many lines `text` has.
fn lines(text: &str) -> usize {
    text.lines().count()
}

/// Whether a copy may be kept: not marked as excluded, and not marked as left out of the history.
fn allowed(excluded: bool, can_include: Option<u32>) -> bool {
    !excluded && can_include != Some(0)
}

static HISTORY: Mutex<History> = Mutex::new(History::new());

/// The clipboard's sequence number after the last copy made by Moorlet.
static OURS: AtomicU32 = AtomicU32::new(0);

fn file() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("moorlet").join("clipboard.json")
}

/// Writes the pinned texts. An error is ignored.
fn save() {
    let text = match HISTORY.lock() {
        Ok(h) => h.to_json(),
        Err(_) => return,
    };
    if text.is_empty() {
        return;
    }
    let path = file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, text);
}

/// Reads the pinned texts, then asks `listener` to be told of each copy.
pub fn start(listener: HWND) {
    if let Ok(text) = std::fs::read_to_string(file())
        && let Ok(mut history) = HISTORY.lock()
    {
        *history = History::from_json(&text);
    }
    if let Err(e) = unsafe { AddClipboardFormatListener(listener) } {
        eprintln!("clipboard: {e}");
    }
}

/// The numbers of the formats that mark a copy as private, and the one that says whether the
/// history may include it.
fn marks() -> (u32, u32, u32) {
    static MARKS: OnceLock<(u32, u32, u32)> = OnceLock::new();
    *MARKS.get_or_init(|| unsafe {
        (
            RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
            RegisterClipboardFormatW(w!("Clipboard Viewer Ignore")),
            RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
        )
    })
}

/// Opens the clipboard for `owner`, trying a few times when another program holds it.
fn open(owner: Option<HWND>) -> bool {
    for attempt in 0..3 {
        if unsafe { OpenClipboard(owner) }.is_ok() {
            return true;
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    false
}

/// The text on the clipboard, or `None` when there is none or it must not be kept.
fn read() -> Option<String> {
    let (exclude, ignore, include) = marks();
    if !open(None) {
        return None;
    }
    let text = (|| unsafe {
        let excluded = IsClipboardFormatAvailable(exclude).is_ok() || IsClipboardFormatAvailable(ignore).is_ok();
        let can_include = if IsClipboardFormatAvailable(include).is_ok() {
            // Present but unreadable: not kept, to be safe.
            let value = (|| {
                let handle = GetClipboardData(include).ok()?;
                let global = HGLOBAL(handle.0);
                if GlobalSize(global) < 4 {
                    return None;
                }
                let ptr = GlobalLock(global) as *const u32;
                if ptr.is_null() {
                    return None;
                }
                let value = ptr.read_unaligned();
                let _ = GlobalUnlock(global);
                Some(value)
            })();
            Some(value.unwrap_or(0))
        } else {
            None
        };
        if !allowed(excluded, can_include) {
            return None;
        }
        let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
        let global = HGLOBAL(handle.0);
        let units = GlobalSize(global) / 2;
        if units > LONGEST + 1 {
            return None;
        }
        let ptr = GlobalLock(global) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let mut n = 0;
        while n < units && *ptr.add(n) != 0 {
            n += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, n));
        let _ = GlobalUnlock(global);
        Some(text)
    })();
    let _ = unsafe { CloseClipboard() };
    text
}

/// Puts `text` on the clipboard, owned by `owner`. Returns whether it worked.
pub fn copy(owner: HWND, text: &str) -> bool {
    if !open(Some(owner)) {
        return false;
    }
    let done = unsafe {
        let _ = EmptyClipboard();
        let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        match GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) {
            Ok(mem) => {
                let ptr = GlobalLock(mem) as *mut u16;
                if ptr.is_null() {
                    let _ = GlobalFree(Some(mem));
                    false
                } else {
                    std::ptr::copy_nonoverlapping(units.as_ptr(), ptr, units.len());
                    let _ = GlobalUnlock(mem);
                    // On success the system owns the memory.
                    if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(mem.0))).is_ok() {
                        true
                    } else {
                        let _ = GlobalFree(Some(mem));
                        false
                    }
                }
            }
            Err(_) => false,
        }
    };
    let _ = unsafe { CloseClipboard() };
    OURS.store(unsafe { GetClipboardSequenceNumber() }, Relaxed);
    done
}

/// The clipboard changed: keeps its text, unless Moorlet put it there.
pub fn changed() {
    if unsafe { GetClipboardSequenceNumber() } == OURS.load(Relaxed) {
        return;
    }
    if let Some(text) = read()
        && let Ok(mut history) = HISTORY.lock()
    {
        history.add(text);
    }
}

/// Opens the history over the bar `owner`: the middle of the main screen, a fifth down. The text
/// picked goes on the clipboard and is pasted into the window the user was in.
pub fn show(owner: HWND) {
    let target = crate::running::foreground();
    let at = unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let area = info.rcWork;
            POINT { x: (area.left + area.right) / 2, y: area.top + (area.bottom - area.top) / 5 }
        } else {
            POINT { x: 640, y: 160 }
        }
    };
    // The texts listed, in the order of the lines: a text copied while the panel is open does not
    // shift the numbers.
    let shown = RefCell::new(Vec::<String>::new());
    // The panel's text of the last panel is still there when the first page is built: this one
    // starts empty.
    let mut first = true;
    let mut build = |_page: usize| {
        let query = if std::mem::take(&mut first) { String::new() } else { panel::typed() };
        let found = HISTORY.lock().map(|h| h.matching(&query)).unwrap_or_default();
        panel::live(SEARCH);
        let mut rows = vec![Row::Input { id: SEARCH, placeholder: "Rechercher dans le presse-papiers".to_string(), value: query.clone() }];
        let mut texts = Vec::new();
        for (section, wanted) in [("Épinglés", true), ("Récents", false)] {
            let group: Vec<&(String, bool)> = found.iter().filter(|(_, pinned)| *pinned == wanted).collect();
            if group.is_empty() {
                continue;
            }
            rows.push(Row::Section(section.to_string()));
            for (text, pinned) in group {
                let i = texts.len();
                let row = rows.len();
                let count = lines(text);
                rows.push(Row::Command {
                    id: ITEM + i,
                    glyph: pinned.then_some('\u{E718}'),
                    text: preview(text),
                    detail: (count > 1).then(|| format!("{count} lignes")),
                });
                panel::dismissible(row, REMOVE + i);
                panel::menu_choice(row, PIN + i, if *pinned { '\u{E77A}' } else { '\u{E718}' }, if *pinned { "Désépingler" } else { "Épingler" });
                texts.push(text.clone());
            }
        }
        if texts.is_empty() {
            let note = if query.trim().is_empty() { "Rien de copié pour l'instant" } else { "Aucun résultat" };
            rows.push(Row::Note(note.to_string()));
        }
        *shown.borrow_mut() = texts;
        Page { title: None, rows }
    };
    let mut toggle = |id: usize| {
        let (kind, i) = if id >= REMOVE {
            (REMOVE, id - REMOVE)
        } else {
            (PIN, id.wrapping_sub(PIN))
        };
        let Some(text) = shown.borrow().get(i).cloned() else { return };
        let Ok(mut history) = HISTORY.lock() else { return };
        let was_pinned = history.is_pinned(&text);
        if kind == PIN {
            if was_pinned {
                history.unpin(&text);
            } else if !history.pin(&text) {
                return;
            }
            drop(history);
            save();
        } else {
            history.remove(&text);
            drop(history);
            if was_pinned {
                save();
            }
        }
    };
    let picked = panel::show(owner, Anchor::Centred(at), &mut build, &mut toggle);
    let text = {
        let shown = shown.borrow();
        match picked {
            SEARCH => shown.first().cloned(),
            id if (ITEM..PIN).contains(&id) => shown.get(id - ITEM).cloned(),
            _ => None,
        }
    };
    if let Some(text) = text {
        pick(owner, target, &text);
    }
}

/// Puts `text` on the clipboard, at the head of the history, and pastes it into `target` when
/// that is safe.
fn pick(owner: HWND, target: HWND, text: &str) {
    let copied = copy(owner, text);
    if let Ok(mut history) = HISTORY.lock() {
        history.add(text.to_string());
    }
    if !copied || target.is_invalid() || !unsafe { IsWindow(Some(target)) }.as_bool() {
        return;
    }
    let mut process = 0u32;
    unsafe { GetWindowThreadProcessId(target, Some(&mut process)) };
    if process == unsafe { GetCurrentProcessId() } {
        return;
    }
    let _ = unsafe { SetForegroundWindow(target) };
    let mut ready = false;
    for _ in 0..10 {
        if unsafe { GetForegroundWindow() } == target {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    if !ready {
        return;
    }
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    let keys = [key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)];
    unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(n: usize) -> History {
        let mut h = History::new();
        for i in 1..=n {
            h.add(format!("texte {i}"));
        }
        h
    }

    #[test]
    fn newest_comes_first_without_duplicates() {
        let mut h = History::new();
        h.add("un".into());
        h.add("deux".into());
        h.add("un".into());
        assert_eq!(h.recent, ["un", "deux"]);
    }

    #[test]
    fn keeps_the_last_twenty() {
        let h = filled(25);
        assert_eq!(h.recent.len(), KEPT);
        assert_eq!(h.recent.last().unwrap(), "texte 6");
        assert_eq!(h.recent[0], "texte 25");
    }

    #[test]
    fn skips_empty_blank_and_long_texts() {
        let mut h = History::new();
        assert!(!h.add(String::new()));
        assert!(!h.add(" \n\t ".into()));
        assert!(!h.add("a".repeat(LONGEST + 1)));
        assert!(h.add("a".repeat(LONGEST)));
        assert_eq!(h.recent.len(), 1);
    }

    #[test]
    fn pinned_texts_leave_the_rotation() {
        let mut h = filled(3);
        assert!(h.pin("texte 1"));
        assert!(!h.recent.contains(&"texte 1".to_string()));
        for i in 0..25 {
            h.add(format!("autre {i}"));
        }
        assert_eq!(h.pinned, ["texte 1"]);
        assert!(!h.add("texte 1".into()));
        assert!(!h.recent.contains(&"texte 1".to_string()));
    }

    #[test]
    fn unpin_and_remove() {
        let mut h = filled(2);
        h.pin("texte 1");
        h.unpin("texte 1");
        assert!(h.pinned.is_empty());
        assert_eq!(h.recent[0], "texte 1");
        h.pin("texte 2");
        h.remove("texte 2");
        h.remove("texte 1");
        assert_eq!(h, History::new());
    }

    #[test]
    fn pinning_stops_at_the_limit() {
        let mut h = History::new();
        for i in 0..PINNED_MAX {
            assert!(h.pin(&format!("épingle {i}")));
        }
        assert!(!h.pin("une de trop"));
        assert_eq!(h.pinned.len(), PINNED_MAX);
    }

    #[test]
    fn matching_ignores_case_and_accents() {
        let mut h = History::new();
        h.add("un bel été".into());
        h.add("hiver".into());
        assert_eq!(h.matching("ÉTÉ"), [("un bel été".to_string(), false)]);
        h.pin("hiver");
        let all = h.matching("");
        assert_eq!(all, [("hiver".to_string(), true), ("un bel été".to_string(), false)]);
    }

    #[test]
    fn preview_is_one_short_line() {
        assert_eq!(preview("a\n\n  b\tc"), "a b c");
        let long = "x".repeat(100);
        assert_eq!(preview(&long), format!("{}…", "x".repeat(80)));
        assert_eq!(lines("a\nb\nc"), 3);
    }

    #[test]
    fn only_the_pinned_texts_are_saved() {
        let mut h = filled(3);
        h.pin("texte 2");
        let back = History::from_json(&h.to_json());
        assert_eq!(back.pinned, ["texte 2"]);
        assert!(back.recent.is_empty());
        assert_eq!(History::from_json("pas du json"), History::new());
    }

    #[test]
    fn private_copies_are_refused() {
        assert!(allowed(false, None));
        assert!(!allowed(true, None));
        assert!(!allowed(false, Some(0)));
        assert!(allowed(false, Some(1)));
    }

    /// A hidden window to own the clipboard.
    fn window() -> HWND {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};
        unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("essai"), WS_POPUP, 0, 0, 1, 1, None, None, None, None).unwrap() }
    }

    // Overwrites the clipboard of this session: run by hand.
    #[test]
    #[ignore]
    fn copies_and_reads_back() {
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        let hwnd = window();
        assert!(copy(hwnd, "moorlet: essai é"));
        assert_eq!(read().as_deref(), Some("moorlet: essai é"));
        assert_eq!(unsafe { GetClipboardSequenceNumber() }, OURS.load(Relaxed));
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    // Overwrites the clipboard of this session: run by hand.
    #[test]
    #[ignore]
    fn skips_excluded_content() {
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        let hwnd = window();
        let (exclude, _, include) = marks();
        let set = |format: u32, bytes: &[u8]| unsafe {
            let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
            let ptr = GlobalLock(mem) as *mut u8;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            let _ = GlobalUnlock(mem);
            SetClipboardData(format, Some(HANDLE(mem.0))).unwrap();
        };
        let text: Vec<u8> = "secret".encode_utf16().chain(std::iter::once(0)).flat_map(|u| u.to_le_bytes()).collect();
        for (format, bytes) in [(exclude, 0u32), (include, 0u32)] {
            unsafe {
                OpenClipboard(Some(hwnd)).unwrap();
                EmptyClipboard().unwrap();
            }
            set(CF_UNICODETEXT.0 as u32, &text);
            set(format, &bytes.to_le_bytes());
            let _ = unsafe { CloseClipboard() };
            assert_eq!(read(), None);
        }
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}
