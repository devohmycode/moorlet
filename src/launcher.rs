//! A launcher: a panel in the top centre of the screen where typing a few letters lists the
//! installed applications that match, and Enter opens the first one.
//!
//! The applications come from the shell's virtual folder of applications (the one the Start menu
//! lists, classic and packaged applications together). They are read on a thread of their own, now
//! and every `EVERY`, so the panel never waits for them.

use std::sync::Mutex;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, IBindCtx};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING,
};
use windows::core::PWSTR;

use crate::panel::{self, Anchor, Page, Row};

/// How often the list of applications is read again (applications installed meanwhile).
const EVERY: Duration = Duration::from_secs(600);
/// How many results the panel lists.
const SHOWN: usize = 8;

/// The command of the panel's text field, and the first of its results (this plus the index).
const SEARCH: usize = 1;
const RESULT: usize = 10;

/// An installed application: its name, and the path that opens it (`shell:AppsFolder\<name the
/// shell parses>`, which suits packaged and classic applications alike).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: String,
}

/// The applications last read.
static CATALOGUE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// Starts the background reader (call once).
pub fn start() {
    std::thread::spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        loop {
            let read = catalogue();
            if !read.is_empty()
                && let Ok(mut latest) = CATALOGUE.lock()
            {
                *latest = read;
            }
            std::thread::sleep(EVERY);
        }
    });
}

/// The shell's string, freed once copied.
unsafe fn take(name: PWSTR) -> Option<String> {
    let text = unsafe { name.to_string().ok() };
    unsafe { CoTaskMemFree(Some(name.0 as *const _)) };
    text.filter(|t| !t.is_empty())
}

/// The installed applications, by name. COM must be initialised on the calling thread, which is
/// not the interface's: reading them can take a moment.
pub fn catalogue() -> Vec<Entry> {
    let mut found: Vec<Entry> = Vec::new();
    unsafe {
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else { return found };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None::<&IBindCtx>, &BHID_EnumItems) else { return found };
        loop {
            let mut item = [None::<IShellItem>];
            let mut fetched = 0u32;
            if items.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = item[0].take() else { break };
            let Some(name) = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|n| take(n)) else { continue };
            let Some(parsing) = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).ok().and_then(|n| take(n)) else { continue };
            found.push(Entry { name, path: format!("shell:AppsFolder\\{parsing}") });
        }
    }
    tidy(found)
}

/// The entries without those that only remove an application, or repeat a name already listed,
/// sorted by name.
fn tidy(entries: Vec<Entry>) -> Vec<Entry> {
    let mut seen = std::collections::HashSet::new();
    let mut kept: Vec<Entry> = entries
        .into_iter()
        .filter(|e| {
            let name = fold(&e.name);
            !name.starts_with("desinstaller") && !name.starts_with("uninstall") && seen.insert(name)
        })
        .collect();
    kept.sort_by_key(|e| fold(&e.name));
    kept
}

/// `text` in lower case, without the accents of the usual Latin letters, so that "Paramètres" and
/// "PARAMETRES" compare equal.
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .collect()
}

/// How well `name` matches `query` (higher is better), or None when it does not.
fn score(query: &str, name: &str) -> Option<u32> {
    let (query, name) = (fold(query.trim()), fold(name));
    if query.is_empty() {
        return None;
    }
    let words: Vec<&str> = name.split([' ', '-', '.']).filter(|w| !w.is_empty()).collect();
    let initials: String = words.iter().filter_map(|w| w.chars().next()).collect();
    if name.starts_with(&query) {
        Some(400)
    } else if words.iter().any(|w| w.starts_with(&query)) {
        Some(300)
    } else if initials.starts_with(&query) {
        Some(200)
    } else if name.contains(&query) {
        Some(100)
    } else {
        None
    }
}

/// The `limit` entries that match `query` best: the best score first, then the shorter name, then
/// the alphabetical order. An empty query matches nothing.
pub fn rank<'a>(query: &str, entries: &'a [Entry], limit: usize) -> Vec<&'a Entry> {
    let mut matches: Vec<(u32, &Entry)> = entries.iter().filter_map(|e| score(query, &e.name).map(|s| (s, e))).collect();
    matches.sort_by(|(a, x), (b, y)| {
        b.cmp(a)
            .then_with(|| x.name.chars().count().cmp(&y.name.chars().count()))
            .then_with(|| fold(&x.name).cmp(&fold(&y.name)))
    });
    matches.into_iter().take(limit).map(|(_, e)| e).collect()
}

/// The results for `query` among the applications read so far, and whether none were read yet.
fn results(query: &str) -> (Vec<Entry>, bool) {
    let Ok(catalogue) = CATALOGUE.lock() else { return (Vec::new(), false) };
    (rank(query, &catalogue, SHOWN).into_iter().cloned().collect(), catalogue.is_empty())
}

/// Opens the launcher over the bar `owner`: the middle of the main screen, a fifth down.
pub fn show(owner: HWND) {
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
    // The panel's text of the last panel is still there when the first page is built: this one
    // starts empty.
    let mut first = true;
    let mut build = |_page: usize| {
        let query = if std::mem::take(&mut first) { String::new() } else { panel::typed() };
        let (found, loading) = results(&query);
        panel::live(SEARCH);
        let mut rows = vec![Row::Input { id: SEARCH, placeholder: "Rechercher une application".to_string(), value: query.clone() }];
        rows.extend(found.iter().enumerate().map(|(i, entry)| Row::App {
            id: RESULT + i,
            path: entry.path.clone(),
            picture: None,
            text: entry.name.clone(),
            switch: None,
        }));
        if found.is_empty() && loading {
            rows.push(Row::Note("Lecture des applications…".to_string()));
        } else if found.is_empty() && !query.trim().is_empty() {
            rows.push(Row::Note("Aucune application".to_string()));
        }
        Page { title: None, rows }
    };
    let picked = panel::show(owner, Anchor::Centred(at), &mut build, &mut |_| {});
    let (found, _) = results(&panel::typed());
    let entry = match picked {
        SEARCH => found.first(),
        id if (RESULT..RESULT + SHOWN).contains(&id) => found.get(id - RESULT),
        _ => None,
    };
    if let Some(entry) = entry {
        crate::launch(&entry.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<Entry> {
        ["Calculatrice", "Visual Studio Code", "Paramètres", "Code Insiders", "Bloc-notes"]
            .iter()
            .map(|n| Entry { name: n.to_string(), path: format!("shell:AppsFolder\\{n}") })
            .collect()
    }

    fn names(query: &str) -> Vec<String> {
        rank(query, &entries(), 8).into_iter().map(|e| e.name.clone()).collect()
    }

    #[test]
    fn finds_a_name_by_its_start() {
        assert_eq!(names("calc").first().map(String::as_str), Some("Calculatrice"));
    }

    #[test]
    fn a_name_start_comes_before_a_word_start() {
        let found = names("code");
        let insiders = found.iter().position(|n| n == "Code Insiders").unwrap();
        let studio = found.iter().position(|n| n == "Visual Studio Code").unwrap();
        assert!(insiders < studio);
    }

    #[test]
    fn finds_a_name_by_its_initials() {
        assert!(names("vsc").contains(&"Visual Studio Code".to_string()));
    }

    #[test]
    fn ignores_accents_and_case() {
        assert!(names("parametres").contains(&"Paramètres".to_string()));
        assert_eq!(names("BLOC"), vec!["Bloc-notes".to_string()]);
    }

    #[test]
    fn matches_nothing_for_an_empty_or_unknown_query() {
        assert!(names("").is_empty());
        assert!(names("   ").is_empty());
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn respects_the_limit() {
        assert_eq!(rank("o", &entries(), 2).len(), 2);
    }

    #[test]
    fn drops_uninstallers_and_repeats() {
        let list = |n: &str| Entry { name: n.to_string(), path: n.to_string() };
        let kept = tidy(vec![list("Zed"), list("Désinstaller Zed"), list("Uninstall Foo"), list("zed"), list("Alpha")]);
        assert_eq!(kept.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["Alpha", "Zed"]);
    }

    // Reads the real applications of this PC: slow and system-dependent.
    #[test]
    #[ignore]
    fn catalogue_lists_apps() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let started = std::time::Instant::now();
        let found = catalogue();
        println!("{} applications in {:?}", found.len(), started.elapsed());
        for entry in found.iter().take(5) {
            println!("first: {}", entry.name);
        }
        let step = (found.len() / 5).max(1);
        for entry in found.iter().step_by(step).take(5) {
            println!("parsing: {} -> {}", entry.name, entry.path);
        }
        assert!(found.len() > 10);
    }
}
