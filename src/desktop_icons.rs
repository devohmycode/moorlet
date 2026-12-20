//! The desktop's icons drawn from the dock's series: the shortcuts on the user's desktop (`.lnk`,
//! `.url`) take the series' icon named like them, and Windows' own icons (This PC, the Recycle
//! Bin, Network, the user's folder, the Control Panel) take theirs. Before an icon is first
//! changed its original is kept in `%LOCALAPPDATA%\Moorlet\desktop-icons\backup.json`, so that
//! applying another series, or none, puts back what Windows showed. The icons are copied beside
//! the backup: deleting a theme leaves no blank icon on the desktop.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ, STGM_READWRITE};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::System::WindowsProgramming::{GetPrivateProfileStringW, WritePrivateProfileStringW};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, IShellLinkW, KF_FLAG_DEFAULT, SHCNE_ASSOCCHANGED, SHCNE_UPDATEITEM, SHCNF_IDLIST, SHCNF_PATHW, SHChangeNotify, SHGetKnownFolderPath, ShellLink};
use windows::core::*;

/// What an icon of the desktop showed before Moorlet changed it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Original {
    /// A `.lnk` shortcut: its icon's file (empty for the target's own) and index.
    Link { icon: String, index: i32 },
    /// A `.url` shortcut: its `IconFile` and `IconIndex` lines, none when absent.
    Url { file: Option<String>, index: Option<String> },
    /// A registry value of Windows' own icons, none when absent.
    Registry { value: Option<String>, expand: bool },
}

/// The originals of the icons Moorlet changed, by the item they belong to (a shortcut's path, or
/// `reg:<key>|<value>`).
#[derive(Serialize, Deserialize, Default)]
struct Backup {
    items: BTreeMap<String, Original>,
    /// The series the icons in use come from, and the folder they were copied to.
    #[serde(default)]
    series: Option<String>,
    #[serde(default)]
    folder: Option<String>,
}

/// The message the desktop's watch sends the window it was given when a file appears there.
pub const WM_DESKTOP_CHANGED: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x53;

/// The watch's registration with Explorer, 0 for none.
static WATCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Until when what the desktop's watch reports is Moorlet's own writing.
static QUIET_UNTIL: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// How long after its own changes Moorlet ignores the desktop's events.
const QUIET: std::time::Duration = std::time::Duration::from_secs(2);

/// Watches the user's desktop for shortcuts created, renamed or rewritten there, posting
/// `WM_DESKTOP_CHANGED` to `target`; or stops watching.
pub fn watch(on: bool, target: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHCNE_CREATE, SHCNE_RENAMEITEM, SHCNE_UPDATEITEM, SHCNRF_InterruptLevel, SHCNRF_ShellLevel, SHChangeNotifyDeregister, SHChangeNotifyEntry, SHChangeNotifyRegister};
    use std::sync::atomic::Ordering;
    let id = WATCH.swap(0, Ordering::SeqCst);
    if id != 0 {
        unsafe {
            let _ = SHChangeNotifyDeregister(id);
        }
    }
    if !on {
        return;
    }
    let Some(dir) = desktop() else { return };
    unsafe {
        let pidl = ILCreateFromPathW(&HSTRING::from(dir.as_os_str()));
        if pidl.is_null() {
            return;
        }
        let entry = SHChangeNotifyEntry { pidl, fRecursive: false.into() };
        // A shortcut rewritten (by an update, or by Explorer with what it had loaded) too.
        let events = (SHCNE_CREATE.0 | SHCNE_RENAMEITEM.0 | SHCNE_UPDATEITEM.0) as i32;
        let id = SHChangeNotifyRegister(target, SHCNRF_InterruptLevel | SHCNRF_ShellLevel, events, WM_DESKTOP_CHANGED, 1, &entry);
        ILFree(Some(pidl));
        WATCH.store(id, Ordering::SeqCst);
    }
}

/// Whether an event of the desktop's watch is someone else's: not one Moorlet's own changes caused.
pub fn foreign_event() -> bool {
    QUIET_UNTIL.lock().ok().and_then(|q| *q).is_none_or(|until| std::time::Instant::now() >= until)
}

fn hush() {
    if let Ok(mut q) = QUIET_UNTIL.lock() {
        *q = Some(std::time::Instant::now() + QUIET);
    }
}

/// Where Windows keeps the icon of each of its own desktop icons, for this user.
const CLSID_ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\CLSID";

/// Windows' own desktop icons: their class, the value of `DefaultIcon` that names the icon (empty
/// for the default one) and the icons of a series that can stand for them, by preference.
const SYSTEM: &[(&str, &str, &[&str])] = &[
    ("{20D04FE0-3AEA-1069-A2D8-08002B30309D}", "", &["ThisPC", "Computer", "MyComputer"]),
    ("{645FF040-5081-101B-9F08-00AA002F954E}", "", &["RecycleBinEmpty", "RecycleBin", "Trash", "TrashEmpty"]),
    ("{645FF040-5081-101B-9F08-00AA002F954E}", "empty", &["RecycleBinEmpty", "RecycleBin", "Trash", "TrashEmpty"]),
    ("{645FF040-5081-101B-9F08-00AA002F954E}", "full", &["RecycleBinFull", "RecycleBin", "Trash", "TrashFull"]),
    ("{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}", "", &["Network"]),
    ("{59031a47-3f72-44a7-89c5-5595fe6b30ee}", "", &["User", "UserFolder", "Home"]),
    ("{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}", "", &["ControlPanel"]),
];

/// Moorlet's folder for the desktop: the backup and the icons in use.
fn base() -> PathBuf {
    let local = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    local.join("Moorlet").join("desktop-icons")
}

fn backup_file() -> PathBuf {
    base().join("backup.json")
}

fn load_backup() -> Backup {
    std::fs::read(backup_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Keeps `backup`, or removes its file when it holds nothing.
fn save_backup(backup: &Backup) -> std::result::Result<(), String> {
    let file = backup_file();
    if backup.items.is_empty() {
        let _ = std::fs::remove_file(&file);
        return Ok(());
    }
    std::fs::create_dir_all(base()).map_err(|e| e.to_string())?;
    let text = serde_json::to_vec_pretty(backup).map_err(|e| e.to_string())?;
    let partial = file.with_extension("json.partial");
    std::fs::write(&partial, text).map_err(|e| e.to_string())?;
    std::fs::rename(&partial, &file).map_err(|e| e.to_string())
}

/// Whether some desktop icon is Moorlet's now.
pub fn changed() -> bool {
    backup_file().is_file()
}

/// The `.ico` names of series `dir`, sorted: shortcuts take icons only.
fn icon_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ico")))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// The first of `wanted` among `names`, letter case aside.
fn system_icon(names: &[String], wanted: &[&str]) -> Option<String> {
    wanted.iter().find_map(|w| names.iter().find(|n| n.eq_ignore_ascii_case(w)).cloned())
}

/// The key a registry value is kept by in the backup.
fn registry_key(class: &str, value: &str) -> String {
    format!("reg:{class}|{value}")
}

/// The class and the value a backup key names, if it names one of Windows' icons.
fn registry_of(key: &str) -> Option<(&str, &str)> {
    key.strip_prefix("reg:")?.split_once('|')
}

/// The user's desktop folder.
fn desktop() -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const _));
        text.map(PathBuf::from)
    }
}

/// The shortcuts on the user's desktop.
fn shortcuts() -> Vec<PathBuf> {
    let Some(dir) = desktop() else { return Vec::new() };
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url")))
        .collect();
    out.sort();
    out
}

fn is_url(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("url"))
}

/// A `.lnk` shortcut loaded, to read or to change.
fn link(path: &Path, mode: windows::Win32::System::Com::STGM) -> Option<(IShellLinkW, IPersistFile)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(path.as_os_str()), mode).ok()?;
        Some((link, file))
    }
}

/// Text up to its first nul.
fn until_nul(buffer: &[u16]) -> String {
    let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

/// The names a shortcut is known by: its own, then its target's file name.
fn candidates(path: &Path) -> Vec<String> {
    let mut out: Vec<String> = path.file_stem().map(|s| s.to_string_lossy().into_owned()).into_iter().collect();
    if !is_url(path)
        && let Some((link, _)) = link(path, STGM_READ)
    {
        let mut buffer = [0u16; 520];
        let mut found = WIN32_FIND_DATAW::default();
        if unsafe { link.GetPath(&mut buffer, &mut found, 0) }.is_ok()
            && let Some(stem) = Path::new(&until_nul(&buffer)).file_stem()
        {
            out.push(stem.to_string_lossy().into_owned());
        }
    }
    out
}

/// A line of a `.url` file's `[InternetShortcut]` section, none when absent.
fn url_line(path: &Path, key: &str) -> Option<String> {
    const ABSENT: &str = "\u{1}absent";
    let mut buffer = [0u16; 1024];
    let length = unsafe {
        GetPrivateProfileStringW(w!("InternetShortcut"), &HSTRING::from(key), &HSTRING::from(ABSENT), Some(&mut buffer), &HSTRING::from(path.as_os_str()))
    } as usize;
    let text = String::from_utf16_lossy(&buffer[..length.min(buffer.len())]);
    (text != ABSENT).then_some(text)
}

/// Writes, or with none removes, a line of a `.url` file's `[InternetShortcut]` section.
fn set_url_line(path: &Path, key: &str, value: Option<&str>) -> bool {
    let file = HSTRING::from(path.as_os_str());
    let key = HSTRING::from(key);
    unsafe {
        match value {
            Some(v) => WritePrivateProfileStringW(w!("InternetShortcut"), &key, &HSTRING::from(v), &file),
            None => WritePrivateProfileStringW(w!("InternetShortcut"), &key, PCWSTR::null(), &file),
        }
    }
    .is_ok()
}

/// The `DefaultIcon` key of class `class`.
fn icon_key(class: &str) -> HSTRING {
    HSTRING::from(format!(r"{CLSID_ROOT}\{class}\DefaultIcon"))
}

/// A value of Windows' own icons, and whether it is to be expanded; none when absent.
fn read_registry(class: &str, value: &str) -> Option<(String, bool)> {
    let (key, name) = (icon_key(class), HSTRING::from(value));
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    unsafe {
        let mut size = 0u32;
        let mut kind = REG_VALUE_TYPE::default();
        if RegGetValueW(HKEY_CURRENT_USER, &key, &name, flags, Some(&mut kind), None, Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        let mut data = vec![0u16; (size as usize).div_ceil(2).max(1)];
        if RegGetValueW(HKEY_CURRENT_USER, &key, &name, flags, Some(&mut kind), Some(data.as_mut_ptr() as *mut _), Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        Some((until_nul(&data), kind == REG_EXPAND_SZ))
    }
}

/// Writes, or with none removes, a value of Windows' own icons.
fn write_registry(class: &str, value: &str, text: Option<&str>, expand: bool) -> bool {
    let (key, name) = (icon_key(class), HSTRING::from(value));
    let result: WIN32_ERROR = unsafe {
        match text {
            Some(text) => {
                let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
                let kind = if expand { REG_EXPAND_SZ } else { REG_SZ };
                RegSetKeyValueW(HKEY_CURRENT_USER, &key, &name, kind.0, Some(wide.as_ptr() as *const _), (wide.len() * 2) as u32)
            }
            None => {
                let result = RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, &name);
                // Already absent is as good.
                if result == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND { ERROR_SUCCESS } else { result }
            }
        }
    };
    result == ERROR_SUCCESS
}

/// What item `key` shows now, kept before Moorlet first changes it.
fn read_original(key: &str) -> Option<Original> {
    if let Some((class, value)) = registry_of(key) {
        let (value, expand) = read_registry(class, value).map_or((None, false), |(v, e)| (Some(v), e));
        return Some(Original::Registry { value, expand });
    }
    let path = Path::new(key);
    if is_url(path) {
        return Some(Original::Url { file: url_line(path, "IconFile"), index: url_line(path, "IconIndex") });
    }
    let (link, _) = link(path, STGM_READ)?;
    let mut buffer = [0u16; 520];
    let mut index = 0;
    unsafe { link.GetIconLocation(&mut buffer, &mut index) }.ok()?;
    Some(Original::Link { icon: until_nul(&buffer), index })
}

/// Gives item `key` the icon in file `icon` (its first), or with none the original `original`.
fn show(key: &str, icon: Option<&Path>, original: &Original) -> bool {
    let icon = icon.map(|p| p.to_string_lossy().into_owned());
    if let Some((class, value)) = registry_of(key) {
        return match (&icon, original) {
            (Some(icon), _) => write_registry(class, value, Some(&format!("{icon},0")), false),
            (None, Original::Registry { value: text, expand }) => write_registry(class, value, text.as_deref(), *expand),
            _ => false,
        };
    }
    let path = Path::new(key);
    if is_url(path) {
        return match (&icon, original) {
            (Some(icon), _) => set_url_line(path, "IconFile", Some(icon)) && set_url_line(path, "IconIndex", Some("0")),
            (None, Original::Url { file, index }) => set_url_line(path, "IconFile", file.as_deref()) && set_url_line(path, "IconIndex", index.as_deref()),
            _ => false,
        };
    }
    let (location, index) = match (&icon, original) {
        (Some(icon), _) => (icon.clone(), 0),
        (None, Original::Link { icon, index }) => (icon.clone(), *index),
        _ => return false,
    };
    let Some((link, file)) = link(path, STGM_READWRITE) else { return false };
    unsafe { link.SetIconLocation(&HSTRING::from(location), index).is_ok() && file.Save(PCWSTR::null(), true).is_ok() }
}

/// Tells Explorer that `path` (or, with none, every icon) changed, so the desktop draws it again.
/// The desktop keeps the picture of a `.url` shortcut through an update: it is told the shortcut
/// left and came back, which makes it read the icon anew.
fn notify(path: Option<&str>) {
    use windows::Win32::UI::Shell::{SHCNE_CREATE, SHCNE_DELETE, SHCNF_FLUSH};
    unsafe {
        match path {
            Some(path) => {
                let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
                let item = Some(wide.as_ptr() as *const _);
                if is_url(Path::new(path)) {
                    SHChangeNotify(SHCNE_DELETE, SHCNF_PATHW | SHCNF_FLUSH, item, None);
                    SHChangeNotify(SHCNE_CREATE, SHCNF_PATHW | SHCNF_FLUSH, item, None);
                } else {
                    SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, item, None);
                }
            }
            None => SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None),
        }
    }
}

/// The icon file a state names, if any.
fn icon_path(state: &Original) -> Option<&str> {
    match state {
        Original::Link { icon, .. } => Some(icon.as_str()).filter(|i| !i.is_empty()),
        Original::Url { file, .. } => file.as_deref(),
        Original::Registry { value, .. } => value.as_deref(),
    }
}

/// Whether item `key` shows icon file `icon` already.
fn shows(key: &str, icon: &str) -> bool {
    match read_original(key) {
        Some(Original::Registry { value: Some(v), .. }) => v.eq_ignore_ascii_case(&format!("{icon},0")),
        Some(Original::Url { file: Some(f), .. }) => f.eq_ignore_ascii_case(icon),
        Some(Original::Link { icon: i, index: 0 }) => i.eq_ignore_ascii_case(icon),
        _ => false,
    }
}

/// Gives the desktop's icons those of series `series` (none: the originals back). An icon the
/// series lacks gets its original back. `fresh` copies the series' icons again (a theme applied);
/// otherwise the icons copied for the same series serve (a new shortcut). Returns how many icons
/// the series gives, or why some could not be changed.
pub fn apply(series: Option<&Path>, fresh: bool) -> std::result::Result<usize, String> {
    let names = series.map(icon_names).unwrap_or_default();
    let mut wanted: BTreeMap<String, String> = BTreeMap::new();
    if !names.is_empty() {
        for path in shortcuts() {
            if let Some(name) = crate::dock_icons::pick(&names, &candidates(&path)) {
                wanted.insert(path.to_string_lossy().into_owned(), name);
            }
        }
        for (class, value, icons) in SYSTEM {
            if let Some(name) = system_icon(&names, icons) {
                wanted.insert(registry_key(class, value), name);
            }
        }
    }

    let mut backup = load_backup();
    let mut failed: Vec<String> = Vec::new();
    let mut touched: Vec<String> = Vec::new();

    // The icons no longer wanted get their original back.
    for (key, original) in backup.items.clone() {
        if wanted.contains_key(&key) {
            continue;
        }
        let gone = registry_of(&key).is_none() && !Path::new(&key).is_file();
        if gone || show(&key, None, &original) {
            backup.items.remove(&key);
            touched.push(key);
        } else {
            failed.push(key);
        }
    }

    // The originals of the icons about to change, kept before any changes.
    for key in wanted.keys() {
        if !backup.items.contains_key(key)
            && let Some(original) = read_original(key)
        {
            backup.items.insert(key.clone(), original);
        }
    }
    // An icon someone gave a shortcut since (neither its original nor Moorlet's) is theirs: only
    // a theme applied replaces it, and the originals' restoring no longer touches it.
    if !fresh {
        let ours = base().to_string_lossy().to_lowercase();
        let chosen: Vec<String> = wanted
            .keys()
            .filter(|key| {
                let Some(original) = backup.items.get(*key) else { return false };
                let Some(now) = read_original(key) else { return false };
                let lower = |s: &Original| icon_path(s).map(str::to_lowercase);
                lower(&now) != lower(original) && !lower(&now).is_some_and(|p| p.starts_with(&ours))
            })
            .cloned()
            .collect();
        for key in chosen {
            wanted.remove(&key);
            backup.items.remove(&key);
        }
    }
    wanted.retain(|key, _| backup.items.contains_key(key));
    save_backup(&backup)?;

    // The icons in use, copied to a folder of their own: Explorer keeps icons by their path, so
    // a new folder makes it read them again. A new shortcut takes its icon from the folder in use.
    let series_text = series.map(|s| s.to_string_lossy().into_owned());
    let reuse = (!fresh && backup.series == series_text).then(|| backup.folder.clone().map(PathBuf::from)).flatten().filter(|f| f.is_dir());
    let folder = (!wanted.is_empty()).then(|| {
        reuse.clone().unwrap_or_else(|| {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or_default();
            base().join(stamp.to_string())
        })
    });
    if let (Some(folder), Some(series)) = (&folder, series) {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        let used: BTreeSet<&String> = wanted.values().collect();
        for name in used {
            let file = format!("{name}.ico");
            if reuse.is_none() || !folder.join(&file).is_file() {
                std::fs::copy(series.join(&file), folder.join(&file)).map_err(|e| format!("{file} : {e}"))?;
            }
        }
    }
    let mut given = 0;
    for (key, name) in &wanted {
        let icon = folder.as_ref().map(|f| f.join(format!("{name}.ico")));
        if let Some(icon) = &icon
            && shows(key, &icon.to_string_lossy())
        {
            given += 1;
            continue;
        }
        let original = &backup.items[key];
        if show(key, icon.as_deref(), original) {
            given += 1;
            touched.push(key.clone());
        } else {
            failed.push(key.clone());
        }
    }
    backup.series = folder.as_ref().and(series_text);
    backup.folder = folder.as_ref().map(|f| f.to_string_lossy().into_owned());
    save_backup(&backup)?;

    // The folders of icons no longer in use.
    for entry in std::fs::read_dir(base()).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() && Some(&path) != folder.as_ref() {
            let _ = std::fs::remove_dir_all(&path);
        }
    }

    if !touched.is_empty() {
        hush();
        for key in &touched {
            if registry_of(key).is_none() {
                notify(Some(key));
            }
        }
        notify(None);
    }

    if failed.is_empty() {
        Ok(given)
    } else {
        let names: Vec<String> = failed
            .iter()
            .map(|k| match registry_of(k) {
                Some((class, _)) => class.to_string(),
                None => Path::new(k).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| k.clone()),
            })
            .collect();
        Err(format!("icônes non modifiées : {}", names.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn finds_windows_icons_by_preference() {
        let series = names(&["Chrome", "recyclebinfull", "Trash", "ThisPC"]);
        assert_eq!(system_icon(&series, &["RecycleBinEmpty", "RecycleBin", "Trash"]).as_deref(), Some("Trash"));
        assert_eq!(system_icon(&series, &["RecycleBinFull", "Trash"]).as_deref(), Some("recyclebinfull"));
        assert_eq!(system_icon(&series, &["Network"]), None);
    }

    #[test]
    fn keys_name_registry_values() {
        let key = registry_key("{645FF040-5081-101B-9F08-00AA002F954E}", "full");
        assert_eq!(registry_of(&key), Some(("{645FF040-5081-101B-9F08-00AA002F954E}", "full")));
        assert_eq!(registry_of(&registry_key("{X}", "")), Some(("{X}", "")));
        assert_eq!(registry_of(r"C:\Users\x\Desktop\Steam.lnk"), None);
    }

    #[test]
    fn keeps_originals_as_written() {
        let mut backup = Backup::default();
        backup.items.insert("a.lnk".into(), Original::Link { icon: String::new(), index: 0 });
        backup.items.insert("b.url".into(), Original::Url { file: None, index: Some("3".into()) });
        backup.items.insert(registry_key("{X}", ""), Original::Registry { value: Some("%SystemRoot%\\x.dll,-1".into()), expand: true });
        let text = serde_json::to_string(&backup).unwrap();
        let back: Backup = serde_json::from_str(&text).unwrap();
        assert_eq!(back.items, backup.items);
    }

    #[test]
    fn reads_only_icons_of_a_series() {
        let dir = std::env::temp_dir().join(format!("moorlet-desktop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("PNG")).unwrap();
        for f in ["Steam.ico", "Chrome.png", "PNG/Edge.png", "ThisPC.ICO"] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        assert_eq!(icon_names(&dir), ["Steam", "ThisPC"]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
