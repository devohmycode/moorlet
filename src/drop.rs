//! Files dropped on the dock: open them with the application of the icon they land on, or pin the
//! programs dropped beside the icons.

use windows::Win32::Foundation::POINT;
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{DragQueryFileW, DragQueryPoint, HDROP, IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

/// What a drop on the dock does.
#[derive(Debug, PartialEq)]
pub enum Drop {
    /// Opens the files with the application of the icon they were dropped on.
    OpenWith { app: String, files: Vec<String> },
    /// Pins these programs (executables, after shortcuts are resolved).
    Pin(Vec<String>),
    /// Nothing to do (a packaged application's icon, or nothing usable).
    Nothing,
}

/// Decides what dropping `files` does: on the icon of `target` (its dock path), or beside the icons.
pub fn decide(target: Option<&str>, files: &[String]) -> Drop {
    match target {
        // Opening files with a packaged application needs the activation manager: not handled yet.
        Some(path) if path.starts_with(crate::running::APPS_FOLDER) => Drop::Nothing,
        Some(path) if !files.is_empty() => Drop::OpenWith { app: path.to_string(), files: files.to_vec() },
        Some(_) => Drop::Nothing,
        None => {
            let programs: Vec<String> = files.iter().filter(|f| f.to_ascii_lowercase().ends_with(".exe")).cloned().collect();
            if programs.is_empty() { Drop::Nothing } else { Drop::Pin(programs) }
        }
    }
}

/// The files of a drop, as paths.
pub fn files(drop: HDROP) -> Vec<String> {
    let count = unsafe { DragQueryFileW(drop, 0xFFFF_FFFF, None) };
    (0..count)
        .filter_map(|i| {
            let length = unsafe { DragQueryFileW(drop, i, None) } as usize;
            let mut buffer = vec![0u16; length + 1];
            let written = unsafe { DragQueryFileW(drop, i, Some(&mut buffer)) } as usize;
            (written > 0).then(|| String::from_utf16_lossy(&buffer[..written]))
        })
        .collect()
}

/// Where the pointer was in the window when the files were dropped.
pub fn point(drop: HDROP) -> POINT {
    let mut at = POINT::default();
    // Whether the point is in the client area does not matter: the dock only accepts drops there.
    let _ = unsafe { DragQueryPoint(drop, &mut at) };
    at
}

/// The program a `.lnk` shortcut points to, or `path` itself when it is not a shortcut to a program
/// or cannot be read.
pub fn resolve(path: &str) -> String {
    if !path.to_ascii_lowercase().ends_with(".lnk") {
        return path.to_string();
    }
    target_of(path).filter(|t| t.to_ascii_lowercase().ends_with(".exe")).unwrap_or_else(|| path.to_string())
}

/// The target path stored in the shortcut file at `path`.
fn target_of(path: &str) -> Option<String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut buffer = [0u16; 520];
        let mut found = WIN32_FIND_DATAW::default();
        link.GetPath(&mut buffer, &mut found, 0).ok()?;
        let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        let target = String::from_utf16_lossy(&buffer[..length]);
        (!target.is_empty()).then_some(target)
    }
}

/// The files as the parameters of a command line, each between quotes.
pub fn quoted(files: &[String]) -> String {
    files.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn opens_files_with_the_icon_they_land_on() {
        let files = list(&["a.txt"]);
        assert_eq!(decide(Some("C:\\x\\code.exe"), &files), Drop::OpenWith { app: "C:\\x\\code.exe".to_string(), files });
    }

    #[test]
    fn leaves_packaged_applications_alone() {
        let target = "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(decide(Some(target), &list(&["a.txt"])), Drop::Nothing);
    }

    #[test]
    fn pins_the_programs_dropped_beside_the_icons() {
        assert_eq!(decide(None, &list(&["C:\\t\\a.EXE", "b.txt"])), Drop::Pin(list(&["C:\\t\\a.EXE"])));
    }

    #[test]
    fn pins_nothing_without_a_program() {
        assert_eq!(decide(None, &list(&["b.txt"])), Drop::Nothing);
    }

    #[test]
    fn quotes_each_file() {
        assert_eq!(quoted(&list(&["C:\\a b\\x.txt", "y.txt"])), "\"C:\\a b\\x.txt\" \"y.txt\"");
    }
}
