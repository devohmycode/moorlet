//! A folder pinned to the dock. A click on its icon shows its newest files above the icon, each with
//! the icon of its type; the folder is read at each opening, without watching the disk.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};

use crate::panel;

/// How many files the panel lists.
pub const SHOWN: usize = 15;

/// The command that opens the folder itself.
const OPEN_FOLDER: usize = 1;
/// The first file command: this plus the file's index opens that file.
const FILE: usize = 100;

/// One entry read from a folder.
struct Found {
    path: PathBuf,
    when: SystemTime,
    attributes: u32,
    file: bool,
}

/// The `limit` newest visible files among `found`, newest first. Folders, hidden files and system
/// files (such as the `desktop.ini` of Downloads) are left out; equal dates are told apart by path.
fn newest(found: Vec<Found>, limit: usize) -> Vec<PathBuf> {
    let hidden = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
    let mut kept: Vec<Found> = found.into_iter().filter(|f| f.file && f.attributes & hidden == 0).collect();
    kept.sort_by(|a, b| b.when.cmp(&a.when).then_with(|| a.path.cmp(&b.path)));
    kept.truncate(limit);
    kept.into_iter().map(|f| f.path).collect()
}

/// The `limit` newest files of `dir` (by the later of creation and modification date), or None
/// when the folder cannot be read. A network folder may make the caller wait: it is read all the
/// same, since it was pinned on purpose.
pub fn newest_in(dir: &Path, limit: usize) -> Option<Vec<PathBuf>> {
    use std::os::windows::fs::MetadataExt;

    let entries = std::fs::read_dir(dir).ok()?;
    let found = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let metadata = entry.metadata().ok()?;
            let modified = metadata.modified().ok();
            let created = metadata.created().ok();
            let when = modified.into_iter().chain(created).max()?;
            Some(Found { path: entry.path(), when, attributes: metadata.file_attributes(), file: metadata.is_file() })
        })
        .collect();
    Some(newest(found, limit))
}

/// Whether a dock path is an ordinary folder (not a packaged application).
pub fn is_folder(path: &str) -> bool {
    crate::running::aumid_of(path).is_none() && Path::new(path).is_dir()
}

thread_local! {
    /// The folder whose panel was opened last.
    static LAST: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Shows the newest files of `folder` in a panel above `at`, and opens the one picked (or the
/// folder itself). A second click on the same icon closes the panel instead of opening it again.
pub fn show(owner: HWND, at: POINT, folder: &str, name: &str) {
    let again = LAST.with(|last| last.borrow().eq_ignore_ascii_case(folder));
    if panel::just_closed_by_click() && again {
        return;
    }
    LAST.with(|last| *last.borrow_mut() = folder.to_string());

    // Read once: the panel is built again every second.
    let files = newest_in(Path::new(folder), SHOWN);
    let mut build = |_: usize| -> panel::Page {
        let mut rows = vec![panel::Row::Section(name.to_string())];
        match &files {
            Some(files) if files.is_empty() => rows.push(panel::Row::Note("Aucun fichier".to_string())),
            Some(files) => {
                for (i, file) in files.iter().enumerate() {
                    let text = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    rows.push(panel::Row::App { id: FILE + i, path: file.to_string_lossy().into_owned(), picture: None, text, switch: None });
                }
            }
            None => rows.push(panel::Row::Note("Dossier introuvable".to_string())),
        }
        if files.is_some() {
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Command { id: OPEN_FOLDER, glyph: Some('\u{E838}'), text: "Ouvrir dans l’Explorateur".to_string(), detail: None });
        }
        panel::Page { title: None, rows }
    };
    let picked = panel::show(owner, panel::Anchor::Above(at), &mut build, &mut |_| {});

    match picked {
        OPEN_FOLDER => crate::launch(folder),
        id if id >= FILE => {
            if let Some(file) = files.as_ref().and_then(|f| f.get(id - FILE)) {
                crate::launch(&file.to_string_lossy());
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant, UNIX_EPOCH};

    fn entry(name: &str, seconds: u64, attributes: u32, file: bool) -> Found {
        Found { path: PathBuf::from(name), when: UNIX_EPOCH + Duration::from_secs(seconds), attributes, file }
    }

    #[test]
    fn newest_first() {
        let found = vec![entry("a", 10, 0, true), entry("b", 30, 0, true), entry("c", 20, 0, true)];
        assert_eq!(newest(found, 15), vec![PathBuf::from("b"), PathBuf::from("c"), PathBuf::from("a")]);
    }

    #[test]
    fn keeps_the_limit() {
        let found: Vec<Found> = (0..20).map(|i| entry(&format!("f{i}"), i, 0, true)).collect();
        let list = newest(found, 15);
        assert_eq!(list.len(), 15);
        assert_eq!(list[0], PathBuf::from("f19"));
    }

    #[test]
    fn leaves_out_hidden_and_system_files() {
        let found = vec![entry("hidden", 3, 2, true), entry("system", 2, 4, true), entry("plain", 1, 0, true)];
        assert_eq!(newest(found, 15), vec![PathBuf::from("plain")]);
    }

    #[test]
    fn leaves_out_folders() {
        let found = vec![entry("dir", 9, 16, false), entry("file", 1, 0, true)];
        assert_eq!(newest(found, 15), vec![PathBuf::from("file")]);
    }

    #[test]
    #[ignore = "reads the user's Downloads folder"]
    fn reads_the_downloads_folder() {
        // The Downloads folder can be moved off the profile: `STACK_TEST_DIR` points at it then.
        let dir = std::env::var("STACK_TEST_DIR").map(PathBuf::from).unwrap_or_else(|_| {
            Path::new(&std::env::var("USERPROFILE").expect("USERPROFILE")).join("Downloads")
        });
        let start = Instant::now();
        let list = newest_in(&dir, SHOWN);
        let took = start.elapsed();
        let list = list.expect("Downloads can be read");
        println!("{} files in {:?}", list.len(), took);
        for file in list.iter().take(5) {
            println!("  {}", file.display());
        }
    }
}
