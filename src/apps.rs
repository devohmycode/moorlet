//! The applications pinned to the dock, kept between runs, and the names shown in tooltips.
//!
//! The pinned list lives in `%APPDATA%\moorlet\dock.json`:
//! `{ "pinned": ["C:\\Windows\\explorer.exe", "shell:AppsFolder\\<AUMID>", ...] }`
//! (an executable's path, a packaged application's AUMID, or a folder's path; see `running` and
//! `stack`). Without that file, the dock starts with
//! those of a default list that exist on this PC, and writes the file.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY};
use windows::core::*;

#[derive(Serialize, Deserialize, Default)]
struct DockFile {
    pinned: Vec<String>,
}

fn dock_file() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("moorlet").join("dock.json")
}

/// The pinned applications, in dock order.
pub fn load_pinned() -> Vec<String> {
    if let Ok(text) = std::fs::read_to_string(dock_file())
        && let Ok(file) = serde_json::from_str::<DockFile>(&text)
    {
        return file.pinned;
    }
    let pinned = default_pinned();
    let _ = save_pinned(&pinned);
    pinned
}

/// Writes the pinned list; a failure only means the change is not kept for the next run.
pub fn save_pinned(pinned: &[String]) -> std::io::Result<PathBuf> {
    let path = dock_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(&DockFile { pinned: pinned.to_vec() }).map_err(std::io::Error::other)?;
    std::fs::write(&path, text)?;
    Ok(path)
}

/// The first run's dock: the applications of this list that exist on this PC.
fn default_pinned() -> Vec<String> {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    [
        r"C:\Windows\explorer.exe".to_string(),
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe".to_string(),
        r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string(),
        format!(r"{local}\Programs\Microsoft VS Code\Code.exe"),
        format!(r"{local}\Programs\Zed\Zed.exe"),
        r"C:\Windows\System32\cmd.exe".to_string(),
        r"C:\Windows\System32\notepad.exe".to_string(),
        r"C:\Windows\System32\Taskmgr.exe".to_string(),
        r"C:\Windows\System32\control.exe".to_string(),
    ]
    .into_iter()
    .filter(|p| Path::new(p).exists())
    .collect()
}

/// A dock item's name: for a packaged application, the name the Start menu shows; for a folder,
/// the name File Explorer shows; for an executable, its file description (what Task Manager shows),
/// else its file name.
pub fn display_name(path: &str) -> String {
    if Path::new(path).is_dir() {
        return shell_name(path).unwrap_or_else(|| path.trim_end_matches('\\').rsplit('\\').next().unwrap_or(path).to_string());
    }
    if crate::running::aumid_of(path).is_some() {
        return shell_name(path).unwrap_or_else(|| path.rsplit('\\').next().unwrap_or(path).to_string());
    }
    file_description(path).unwrap_or_else(|| {
        Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
    })
}

/// The shell's display name for a parsing name such as `shell:AppsFolder\<AUMID>`.
fn shell_name(item: &str) -> Option<String> {
    unsafe {
        let shell_item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(item), None).ok()?;
        let name = shell_item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        text.filter(|t| !t.is_empty())
    }
}

fn file_description(path: &str) -> Option<String> {
    unsafe {
        let file = HSTRING::from(path);
        let size = GetFileVersionInfoSizeW(&file, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(&file, None, size, block.as_mut_ptr() as *mut _).ok()?;

        // The first language and code page the resource declares.
        let mut value = std::ptr::null_mut();
        let mut len = 0u32;
        if !VerQueryValueW(block.as_ptr() as *const _, w!("\\VarFileInfo\\Translation"), &mut value, &mut len).as_bool() || len < 4 {
            return None;
        }
        let pair = value as *const u16;
        let (lang, codepage) = (*pair, *pair.add(1));
        let field = |name: &str| -> Option<String> {
            let key = HSTRING::from(format!("\\StringFileInfo\\{lang:04x}{codepage:04x}\\{name}"));
            let mut value = std::ptr::null_mut();
            let mut len = 0u32;
            if !VerQueryValueW(block.as_ptr() as *const _, &key, &mut value, &mut len).as_bool() || len == 0 {
                return None;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(value as *const u16, len as usize));
            let text = text.trim_end_matches('\0').trim();
            (!text.is_empty()).then(|| text.to_string())
        };
        pick_name(field("FileDescription"), field("ProductName"))
    }
}

/// An executable's name from its description, or from its product's name when the description
/// only names the runtime it is built on (GitHub Desktop says « Electron »).
fn pick_name(description: Option<String>, product: Option<String>) -> Option<String> {
    const RUNTIMES: [&str; 6] = ["electron", "chromium", "node.js", "cefsharp", "java(tm) platform se binary", "tauri app"];
    match description {
        Some(d) if !RUNTIMES.contains(&d.to_lowercase().as_str()) => Some(d),
        d => product.filter(|p| !RUNTIMES.contains(&p.to_lowercase().as_str())).or(d),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_an_electron_application_by_its_product() {
        let s = |t: &str| Some(t.to_string());
        assert_eq!(pick_name(s("Electron"), s("GitHub Desktop")), s("GitHub Desktop"));
        assert_eq!(pick_name(s("Visual Studio Code"), s("Visual Studio Code")), s("Visual Studio Code"));
        assert_eq!(pick_name(None, s("Discord")), s("Discord"));
        // Both generic: the description is all there is.
        assert_eq!(pick_name(s("Electron"), s("Electron")), s("Electron"));
        assert_eq!(pick_name(None, None), None);
    }

    #[test]
    fn an_old_dock_file_reads_as_is() {
        let text = r#"{ "pinned": ["C:\\Windows\\explorer.exe", "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"] }"#;
        let file: DockFile = serde_json::from_str(text).unwrap();
        assert_eq!(
            file.pinned,
            vec!["C:\\Windows\\explorer.exe".to_string(), "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".to_string()]
        );
    }

    #[test]
    fn a_folder_pin_is_a_plain_path() {
        let pinned = vec!["C:\\Windows\\explorer.exe".to_string(), "C:\\Users\\Public\\Downloads".to_string()];
        let text = serde_json::to_string_pretty(&DockFile { pinned: pinned.clone() }).unwrap();
        assert!(text.contains("\"pinned\""));
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 1);
        assert_eq!(serde_json::from_str::<DockFile>(&text).unwrap().pinned, pinned);
    }
}
