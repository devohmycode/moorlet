//! A launcher: a panel in the top centre of the screen where typing a few letters lists the
//! installed applications that match, and Enter opens the first one. It also lists the open
//! windows, the files opened lately and a few pages of Windows Settings, and shows the value of an
//! arithmetic expression, which Enter copies.
//!
//! The applications come from the shell's virtual folder of applications (the one the Start menu
//! lists, classic and packaged applications together). They are read on a thread of their own, now
//! and every `EVERY`, so the panel never waits for them. The windows and the recent files are read
//! once when the launcher opens, not at every key: only the search over them is redone while typing.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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
/// How many lines each section lists, at most.
const APPS_SHOWN: usize = 6;
const WINDOWS_SHOWN: usize = 3;
const FILES_SHOWN: usize = 3;
const SETTINGS_SHOWN: usize = 3;
/// How many recent files are read when the launcher opens (the search then picks among them).
const FILES_READ: usize = 40;

/// The commands of the panel: its text field, the calculation, and the first line of each
/// section (this plus the index).
const SEARCH: usize = 1;
const SUM: usize = 2;
const RESULT: usize = 10;
const WINDOW: usize = 30;
const FILE: usize = 40;
const SETTING: usize = 50;

/// A page of Windows Settings the launcher offers: its name, other words it is found by, and the
/// URI that opens it.
struct Setting {
    name: &'static str,
    words: &'static str,
    uri: &'static str,
}

const SETTINGS: [Setting; 22] = [
    Setting { name: "Wi-Fi", words: "wifi reseau sans fil internet", uri: "ms-settings:network-wifi" },
    Setting { name: "Réseau et Internet", words: "reseau internet connexion ethernet", uri: "ms-settings:network-status" },
    Setting { name: "VPN", words: "vpn reseau prive", uri: "ms-settings:network-vpn" },
    Setting { name: "Bluetooth et appareils", words: "bluetooth appareils casque ecouteurs", uri: "ms-settings:bluetooth" },
    Setting { name: "Son", words: "son audio volume haut-parleurs micro", uri: "ms-settings:sound" },
    Setting { name: "Affichage", words: "affichage ecran resolution luminosite echelle", uri: "ms-settings:display" },
    Setting { name: "Éclairage nocturne", words: "eclairage nocturne lumiere bleue nuit", uri: "ms-settings:nightlight" },
    Setting { name: "Arrière-plan", words: "arriere-plan fond d'ecran image bureau", uri: "ms-settings:personalization-background" },
    Setting { name: "Couleurs", words: "couleurs mode sombre clair accentuation", uri: "ms-settings:personalization-colors" },
    Setting { name: "Thèmes", words: "themes personnalisation", uri: "ms-settings:themes" },
    Setting { name: "Notifications", words: "notifications alertes ne pas deranger", uri: "ms-settings:notifications" },
    Setting { name: "Alimentation et mise en veille", words: "alimentation veille batterie energie", uri: "ms-settings:powersleep" },
    Setting { name: "Stockage", words: "stockage disque espace", uri: "ms-settings:storagesense" },
    Setting { name: "Applications installées", words: "applications installees programmes desinstaller", uri: "ms-settings:appsfeatures" },
    Setting { name: "Applications par défaut", words: "applications par defaut navigateur ouvrir avec", uri: "ms-settings:defaultapps" },
    Setting { name: "Applications au démarrage", words: "demarrage automatique applications", uri: "ms-settings:startupapps" },
    Setting { name: "Imprimantes et scanners", words: "imprimantes scanners impression", uri: "ms-settings:printers" },
    Setting { name: "Souris et pavé tactile", words: "souris pave tactile touchpad pointeur", uri: "ms-settings:mousetouchpad" },
    Setting { name: "Date et heure", words: "date heure horloge fuseau", uri: "ms-settings:dateandtime" },
    Setting { name: "Langue et région", words: "langue region clavier format", uri: "ms-settings:regionlanguage" },
    Setting { name: "Windows Update", words: "mises a jour mise a jour update", uri: "ms-settings:windowsupdate" },
    Setting { name: "Informations système", words: "a propos systeme nom du pc version about", uri: "ms-settings:about" },
];

/// An installed application: its name, and the path that opens it (`shell:AppsFolder\<name the
/// shell parses>`, which suits packaged and classic applications alike).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: String,
}

/// The applications last read.
static CATALOGUE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// The recent files last read. Reading them follows up to a hundred shortcuts, a few tenths of a
/// second: done in the background, so the launcher opens at once with the files of the time
/// before.
static RECENT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// A reading of the recent files is under way.
static READING_RECENT: AtomicBool = AtomicBool::new(false);

/// Reads the recent files again in the background, unless a reading is already under way.
fn refresh_recent() {
    if READING_RECENT.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let files = crate::recent::latest(FILES_READ);
        if let Ok(mut recent) = RECENT.lock() {
            *recent = files;
        }
        READING_RECENT.store(false, Ordering::Release);
    });
}

/// Starts the background readers (call once).
pub fn start() {
    refresh_recent();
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
pub(crate) fn fold(text: &str) -> String {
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

/// An open window, as the launcher lists it.
struct Window {
    hwnd: HWND,
    title: String,
    /// Its application's name, to find it by: the catalogue's name, else its file's.
    app: String,
    /// Its application's dock item, for its icon.
    item: String,
}

/// What the launcher searches besides the applications and the settings, read once when it
/// opens: reading it again at every key would slow typing down.
struct Opening {
    windows: Vec<Window>,
    files: Vec<PathBuf>,
}

/// Reads the open windows, and takes the recent files last read in the background (then reads
/// them again for the next time).
fn read_opening(catalogue: &[Entry]) -> Opening {
    let windows = crate::running::open_windows()
        .into_iter()
        .filter_map(|(hwnd, item)| {
            let title = crate::window_title(hwnd);
            if title.is_empty() {
                return None;
            }
            let app = catalogue
                .iter()
                .find(|e| e.path.eq_ignore_ascii_case(&item))
                .map(|e| e.name.clone())
                .or_else(|| std::path::Path::new(&item).file_stem().map(|s| s.to_string_lossy().into_owned()))
                .unwrap_or_default();
            Some(Window { hwnd, title, app, item })
        })
        .collect();
    let files = RECENT.lock().map(|r| r.clone()).unwrap_or_default();
    refresh_recent();
    Opening { windows, files }
}

/// What the launcher lists for `query`, section by section; the sections other than the
/// applications hold indexes into `opening.windows`, `opening.files` and `SETTINGS`.
struct Found {
    /// The value of the query, written, when it is a calculation.
    sum: Option<String>,
    apps: Vec<Entry>,
    windows: Vec<usize>,
    files: Vec<usize>,
    settings: Vec<usize>,
}

fn find(query: &str, catalogue: &[Entry], opening: &Opening) -> Found {
    let file_name = |path: &PathBuf| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Found {
        sum: crate::calc::evaluate(query).map(crate::calc::written),
        apps: rank(query, catalogue, APPS_SHOWN).into_iter().cloned().collect(),
        windows: pick(opening.windows.len(), WINDOWS_SHOWN, |i| {
            let window = &opening.windows[i];
            score(query, &window.title).max(score(query, &window.app))
        }),
        files: pick(opening.files.len(), FILES_SHOWN, |i| score(query, &file_name(&opening.files[i]))),
        settings: pick(SETTINGS.len(), SETTINGS_SHOWN, |i| {
            score(query, SETTINGS[i].name).max(score(query, SETTINGS[i].words).map(|s| s.min(300)))
        }),
    }
}

/// The indexes of the `limit` items, among `count`, that match best: the best score first, then
/// the order they came in.
fn pick(count: usize, limit: usize, score_of: impl Fn(usize) -> Option<u32>) -> Vec<usize> {
    let mut matches: Vec<(u32, usize)> = (0..count).filter_map(|i| score_of(i).map(|s| (s, i))).collect();
    // A stable sort keeps the order they came in at equal scores.
    matches.sort_by_key(|m| std::cmp::Reverse(m.0));
    matches.into_iter().take(limit).map(|(_, i)| i).collect()
}

/// `title` cut to 60 characters, with an ellipsis, so the panel does not grow with a long title.
fn shortened(title: &str) -> String {
    if title.chars().count() <= 60 {
        title.to_string()
    } else {
        title.chars().take(59).chain(std::iter::once('…')).collect()
    }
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
    let catalogue = CATALOGUE.lock().map(|c| c.clone()).unwrap_or_default();
    let opening = read_opening(&catalogue);
    let loading = catalogue.is_empty();
    let mut first = true;
    let mut build = |_page: usize| {
        let query = if std::mem::take(&mut first) { String::new() } else { panel::typed() };
        let found = find(&query, &catalogue, &opening);
        panel::live(SEARCH);
        let mut rows = vec![Row::Input { id: SEARCH, placeholder: "Rechercher ou calculer".to_string(), value: query.clone() }];
        if let Some(sum) = &found.sum {
            rows.push(Row::Command { id: SUM, glyph: Some('\u{E8EF}'), text: format!("= {sum}"), detail: Some("Entrée copie".to_string()) });
        }
        if !found.apps.is_empty() {
            rows.push(Row::Section("Applications".to_string()));
            rows.extend(found.apps.iter().enumerate().map(|(i, entry)| Row::App {
                id: RESULT + i,
                path: entry.path.clone(),
                picture: None,
                text: entry.name.clone(),
                switch: None,
            }));
        }
        if !found.windows.is_empty() {
            rows.push(Row::Section("Fenêtres ouvertes".to_string()));
            rows.extend(found.windows.iter().enumerate().map(|(i, &w)| Row::App {
                id: WINDOW + i,
                path: opening.windows[w].item.clone(),
                picture: None,
                text: shortened(&opening.windows[w].title),
                switch: None,
            }));
        }
        if !found.files.is_empty() {
            rows.push(Row::Section("Fichiers récents".to_string()));
            rows.extend(found.files.iter().enumerate().map(|(i, &f)| {
                let path = &opening.files[f];
                Row::Command {
                    id: FILE + i,
                    glyph: Some('\u{E8A5}'),
                    text: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    detail: path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()),
                }
            }));
        }
        if !found.settings.is_empty() {
            rows.push(Row::Section("Paramètres Windows".to_string()));
            rows.extend(found.settings.iter().enumerate().map(|(i, &s)| Row::Command {
                id: SETTING + i,
                glyph: Some('\u{E713}'),
                text: SETTINGS[s].name.to_string(),
                detail: None,
            }));
        }
        let nothing = found.sum.is_none()
            && found.apps.is_empty()
            && found.windows.is_empty()
            && found.files.is_empty()
            && found.settings.is_empty();
        if nothing && loading {
            rows.push(Row::Note("Lecture des applications…".to_string()));
        } else if nothing && !query.trim().is_empty() {
            rows.push(Row::Note("Aucun résultat".to_string()));
        }
        Page { title: None, rows }
    };
    let picked = panel::show(owner, Anchor::Centred(at), &mut build, &mut |_| {});
    let found = find(&panel::typed(), &catalogue, &opening);
    // Enter with no line highlighted takes the first thing listed, in the order of the page.
    let picked = if picked != SEARCH {
        picked
    } else if found.sum.is_some() {
        SUM
    } else if !found.apps.is_empty() {
        RESULT
    } else if !found.windows.is_empty() {
        WINDOW
    } else if !found.files.is_empty() {
        FILE
    } else if !found.settings.is_empty() {
        SETTING
    } else {
        return;
    };
    match picked {
        SUM => {
            if let Some(sum) = &found.sum {
                crate::clipboard::copy(owner, sum);
            }
        }
        id if (RESULT..RESULT + APPS_SHOWN).contains(&id) => {
            if let Some(entry) = found.apps.get(id - RESULT) {
                crate::launch(&entry.path);
            }
        }
        id if (WINDOW..WINDOW + WINDOWS_SHOWN).contains(&id) => {
            if let Some(window) = found.windows.get(id - WINDOW).and_then(|&w| opening.windows.get(w)) {
                crate::running::bring_to_front(window.hwnd);
            }
        }
        id if (FILE..FILE + FILES_SHOWN).contains(&id) => {
            if let Some(path) = found.files.get(id - FILE).and_then(|&f| opening.files.get(f)) {
                crate::launch(&path.to_string_lossy());
            }
        }
        id if (SETTING..SETTING + SETTINGS_SHOWN).contains(&id) => {
            if let Some(setting) = found.settings.get(id - SETTING).and_then(|&s| SETTINGS.get(s)) {
                crate::launch(setting.uri);
            }
        }
        _ => {}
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

    fn opening() -> Opening {
        let window = |title: &str, app: &str| Window {
            hwnd: HWND::default(),
            title: title.to_string(),
            app: app.to_string(),
            item: format!("shell:AppsFolder\\{app}"),
        };
        Opening {
            windows: vec![window("Sans titre - Bloc-notes", "Bloc-notes"), window("Moorlet – GitHub", "Firefox")],
            files: ["C:\\docs\\budget 2026.xlsx", "C:\\docs\\notes.txt", "C:\\photos\\vacances.jpg", "C:\\docs\\budget 2025.xlsx"]
                .iter()
                .map(PathBuf::from)
                .collect(),
        }
    }

    fn look(query: &str) -> Found {
        find(query, &entries(), &opening())
    }

    fn setting_names(found: &Found) -> Vec<&'static str> {
        found.settings.iter().map(|&i| SETTINGS[i].name).collect()
    }

    #[test]
    fn a_calculation_is_found() {
        assert_eq!(look("2+2").sum.as_deref(), Some("4"));
        assert_eq!(look("bloc").sum, None);
    }

    #[test]
    fn finds_windows_by_title_and_by_application() {
        let found = look("bloc");
        assert!(found.apps.iter().any(|e| e.name == "Bloc-notes"));
        assert_eq!(found.windows, vec![0]);
        assert_eq!(look("firefox").windows, vec![1]);
    }

    #[test]
    fn finds_recent_files_newest_first() {
        assert_eq!(look("budget").files, vec![0, 3]);
    }

    #[test]
    fn finds_settings_by_name_and_by_words() {
        assert_eq!(setting_names(&look("wifi")).first(), Some(&"Wi-Fi"));
        assert!(setting_names(&look("mise a jour")).contains(&"Windows Update"));
        assert_eq!(setting_names(&look("son")).first(), Some(&"Son"));
    }

    #[test]
    fn sections_respect_their_limits() {
        let window = |i: usize| Window {
            hwnd: HWND::default(),
            title: format!("Fenêtre {i} e"),
            app: String::new(),
            item: String::new(),
        };
        let opening = Opening {
            windows: (0..10).map(window).collect(),
            files: (0..10).map(|i| PathBuf::from(format!("C:\\e\\fichier e {i}.txt"))).collect(),
        };
        let apps: Vec<Entry> = (0..20).map(|i| Entry { name: format!("Éditeur {i}"), path: format!("p{i}") }).collect();
        let found = find("e", &apps, &opening);
        assert_eq!(found.apps.len(), APPS_SHOWN);
        assert_eq!(found.windows.len(), WINDOWS_SHOWN);
        assert_eq!(found.files.len(), FILES_SHOWN);
        assert!(found.settings.len() <= SETTINGS_SHOWN);
    }

    #[test]
    fn an_empty_query_finds_nothing() {
        let found = look("");
        assert!(found.sum.is_none() && found.apps.is_empty() && found.windows.is_empty());
        assert!(found.files.is_empty() && found.settings.is_empty());
    }

    #[test]
    fn the_settings_table_is_well_formed() {
        let mut names = std::collections::HashSet::new();
        for setting in &SETTINGS {
            assert!(setting.uri.starts_with("ms-settings:"), "{}", setting.name);
            assert!(names.insert(setting.name), "{}", setting.name);
            assert_eq!(fold(setting.words), setting.words, "{}", setting.name);
        }
    }

    #[test]
    fn long_titles_are_shortened() {
        assert_eq!(shortened("court"), "court");
        let long = "x".repeat(100);
        assert_eq!(shortened(&long).chars().count(), 60);
        assert!(shortened(&long).ends_with('…'));
    }

    // Reads the windows and recent files of this PC: system-dependent.
    #[test]
    #[ignore]
    fn opening_is_quick() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        // What the launcher pays when it opens: the windows, and the files already read.
        let started = std::time::Instant::now();
        let opening = read_opening(&[]);
        let took = started.elapsed();
        println!("{} windows, {} files in {:?} at the opening", opening.windows.len(), opening.files.len(), took);
        assert!(took < Duration::from_millis(300));
        // What the background pays, away from the panel.
        let started = std::time::Instant::now();
        let files = crate::recent::latest(FILES_READ);
        println!("{} files read in {:?} in the background", files.len(), started.elapsed());
    }

    // The cost of one search, as paid at every key.
    #[test]
    #[ignore]
    fn typing_stays_fast() {
        let mut apps: Vec<Entry> = (0..1500).map(|i| Entry { name: format!("Application {i}"), path: format!("p{i}") }).collect();
        apps.extend(entries());
        let opening = Opening {
            windows: (0..30)
                .map(|i| Window { hwnd: HWND::default(), title: format!("Document {i} - Code"), app: "Visual Studio Code".to_string(), item: String::new() })
                .collect(),
            files: (0..40).map(|i| PathBuf::from(format!("C:\\docs\\code {i}.txt"))).collect(),
        };
        for query in ["c", "co", "cod", "code", "2+2"] {
            let started = std::time::Instant::now();
            for _ in 0..100 {
                std::hint::black_box(find(query, &apps, &opening));
            }
            let each = started.elapsed() / 100;
            println!("{query:?}: {each:?} per search");
            assert!(each < Duration::from_millis(10));
        }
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
