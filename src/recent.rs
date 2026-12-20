//! The files an application opened lately, for its dock icon's menu, and the files opened lately
//! by any application, for the launcher.
//!
//! Windows keeps a shortcut to each file opened lately in the user's Recent folder. A file belongs
//! to the application Windows opens its type with: the application's executable, or its AUMID for
//! a packaged application. A file opened with another application than its type's is not listed
//! under that one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR, ASSOCSTR_APPID, ASSOCSTR_EXECUTABLE, AssocQueryStringW, IShellLinkW, SLGP_RAWPATH, ShellLink,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};

/// At most this many of the newest shortcuts are read: older files are not "recent" any more.
const SHORTCUTS_READ: usize = 150;

/// The files opened lately with the dock item matched by `key` (see `running::item_key`), newest
/// first, at most `limit`, each still there.
pub fn files_for(key: &str, limit: usize) -> Vec<PathBuf> {
    let mut handlers: HashMap<String, bool> = HashMap::new();
    walk(limit, |target| {
        let Some(ext) = target.extension().map(|x| format!(".{}", x.to_string_lossy().to_lowercase())) else { return false };
        *handlers.entry(ext.clone()).or_insert_with(|| opens_with(&ext, key))
    })
}

/// The files opened lately, whatever opened them, newest first, at most `limit`, each still there.
pub fn latest(limit: usize) -> Vec<PathBuf> {
    walk(limit, |_| true)
}

/// The targets of the newest shortcuts of the Recent folder that `keep` accepts, newest first, at
/// most `limit`, each a file still there, once each.
fn walk(limit: usize, mut keep: impl FnMut(&Path) -> bool) -> Vec<PathBuf> {
    let Some(appdata) = std::env::var_os("APPDATA") else { return Vec::new() };
    let folder = PathBuf::from(appdata).join(r"Microsoft\Windows\Recent");
    let Ok(entries) = std::fs::read_dir(&folder) else { return Vec::new() };
    let mut shortcuts: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    shortcuts.sort_by(|a, b| b.0.cmp(&a.0));

    let Ok(link) = (unsafe { CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) }) else { return Vec::new() };
    let mut files: Vec<PathBuf> = Vec::new();
    for (_, shortcut) in shortcuts.into_iter().take(SHORTCUTS_READ) {
        let Some(target) = target_of(&link, &shortcut) else { continue };
        // A file on another computer could make the menu wait: left out.
        if target.to_string_lossy().starts_with(r"\\") {
            continue;
        }
        if keep(&target) && target.is_file() && !files.iter().any(|f| f == &target) {
            files.push(target);
            if files.len() == limit {
                break;
            }
        }
    }
    files
}

/// What `shortcut` points to.
fn target_of(link: &IShellLinkW, shortcut: &Path) -> Option<PathBuf> {
    unsafe {
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(shortcut.as_os_str()), STGM_READ).ok()?;
        let mut buffer = [0u16; 1024];
        link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).ok()?;
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
    }
}

/// Whether Windows opens files of type `ext` with the dock item matched by `key`.
fn opens_with(ext: &str, key: &str) -> bool {
    match key.strip_prefix("aumid:") {
        Some(aumid) => association(ext, ASSOCSTR_APPID).is_some_and(|id| id.to_lowercase() == aumid),
        None => association(ext, ASSOCSTR_EXECUTABLE).is_some_and(|exe| crate::running::exe_name(&exe) == key),
    }
}

/// What Windows associates with file type `ext`: its executable, or its application id.
fn association(ext: &str, what: ASSOCSTR) -> Option<String> {
    let ext = HSTRING::from(ext);
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    unsafe { AssocQueryStringW(ASSOCF_NONE, what, &ext, PCWSTR::null(), Some(PWSTR(buffer.as_mut_ptr())), &mut len).ok().ok()? };
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(0);
    (end > 0).then(|| String::from_utf16_lossy(&buffer[..end]))
}
