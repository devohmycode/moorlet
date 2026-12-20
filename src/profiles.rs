//! Saving, exporting and restoring the options: named profiles and dated exports.
//!
//! A snapshot holds the options (`settings.json`) and the pinned applications (`dock.json`); the
//! caches and measurements (usage readings, devices, speed tests) are never part of it. Profiles
//! live in `%APPDATA%\moorlet\profiles\<name>.json`, exports in `Documents\Moorlet`, both as
//! `{ "version": 1, "settings": { ... }, "pinned": [ ... ] }`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Documents, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

use crate::settings::Settings;

/// The newest format this Moorlet reads.
const VERSION: u32 = 1;

/// The file `apply` keeps of the options it replaces, so that the change can be undone.
const BACKUP: &str = "_avant-import";

/// What a profile or an export holds: the options and the pinned applications.
#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    /// The format's version, 1 for now: a later Moorlet can read older files.
    pub version: u32,
    pub settings: Settings,
    pub pinned: Vec<String>,
}

/// A snapshot of `settings` and `pinned`, without the fields that describe this run rather than
/// a choice of the user (the alerts already sent, Do Not Disturb's end, the taskbar's saved state).
pub fn take(settings: &Settings, pinned: &[String]) -> Snapshot {
    let mut settings = settings.clone();
    settings.ai_alerts_sent = Vec::new();
    settings.quiet_until = None;
    settings.taskbar_state = None;
    Snapshot { version: VERSION, settings, pinned: pinned.to_vec() }
}

/// `incoming`, with the fields that describe this run put back from `current`: a profile must
/// never erase the taskbar state that is still to be given back.
pub fn merge(current: &Settings, incoming: Settings) -> Settings {
    let mut merged = incoming;
    merged.ai_alerts_sent = current.ai_alerts_sent.clone();
    merged.quiet_until = current.quiet_until;
    merged.taskbar_state = current.taskbar_state;
    merged
}

/// A file name that is safe on Windows for the name typed, or none when nothing is left of it.
fn file_name(name: &str) -> Option<String> {
    let cleaned: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']);
    let cut: String = cleaned.chars().take(60).collect();
    let cut = cut.trim_end_matches(['.', ' ']);
    if cut.is_empty() { None } else { Some(format!("{cut}.json")) }
}

/// The export's file name for a local date and time.
fn export_name(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> String {
    format!("moorlet-{year:04}-{month:02}-{day:02}-{hour:02}{minute:02}.json")
}

/// `--after <pid>` in the command line: the process to wait for before starting.
pub fn after_pid(args: &[String]) -> Option<u32> {
    let at = args.iter().position(|a| a == "--after")?;
    args.get(at + 1)?.parse().ok()
}

fn app_data() -> PathBuf {
    std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir())
}

/// Where the named profiles are kept.
pub fn profiles_dir() -> PathBuf {
    app_data().join("moorlet").join("profiles")
}

/// Where exports are written and imports are read: `Moorlet` in the user's Documents folder.
pub fn exports_dir() -> PathBuf {
    documents_dir().join("Moorlet")
}

/// The user's Documents folder, wherever Windows moved it.
pub fn documents_dir() -> PathBuf {
    let documents = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None).ok().and_then(|path| {
            let text = path.to_string().ok();
            CoTaskMemFree(Some(path.0 as *const _));
            text
        })
    };
    match documents {
        Some(text) if !text.is_empty() => PathBuf::from(text),
        _ => PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Documents"),
    }
}

/// The `.json` files of `dir` by name, each with its name shown (the file's, without extension).
pub fn list(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
        .filter_map(|p| Some((p.file_stem()?.to_string_lossy().into_owned(), p)))
        .collect();
    files.sort_by_key(|(name, _)| name.to_lowercase());
    files
}

fn write(path: PathBuf, snapshot: &Snapshot) -> std::io::Result<PathBuf> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(snapshot).map_err(std::io::Error::other)?;
    std::fs::write(&path, text)?;
    Ok(path)
}

/// Keeps `snapshot` as the profile called `name`.
pub fn save_profile(name: &str, snapshot: &Snapshot) -> std::io::Result<PathBuf> {
    let file = file_name(name).ok_or_else(|| std::io::Error::other("nom de profil vide"))?;
    write(profiles_dir().join(file), snapshot)
}

/// Writes `snapshot` to a new dated file in `exports_dir`.
pub fn export(snapshot: &Snapshot) -> std::io::Result<PathBuf> {
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    write(exports_dir().join(export_name(now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute)), snapshot)
}

/// A snapshot from a file's text; the message, in French, says why a file is refused.
pub fn parse(text: &str) -> Result<Snapshot, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| "Ce fichier n'est pas un fichier de réglages Moorlet.".to_string())?;
    match value.get("version").and_then(|v| v.as_u64()) {
        None => return Err("Ce fichier n'est pas un fichier de réglages Moorlet.".to_string()),
        Some(v) if v > u64::from(VERSION) => return Err("Ce fichier vient d'une version plus récente de Moorlet.".to_string()),
        Some(_) => {}
    }
    serde_json::from_value(value).map_err(|_| "Ce fichier de réglages est incomplet ou abîmé.".to_string())
}

/// The snapshot in the file at `path`.
pub fn read(path: &Path) -> Result<Snapshot, String> {
    let text = std::fs::read_to_string(path).map_err(|_| "Ce fichier est illisible.".to_string())?;
    parse(&text)
}

/// Makes `snapshot` the saved options and pinned applications, after keeping the present ones in
/// the profile `_avant-import`. Moorlet has to restart to use them.
pub fn apply(snapshot: Snapshot, current: &Settings, current_pinned: &[String]) -> std::io::Result<()> {
    write(profiles_dir().join(format!("{BACKUP}.json")), &take(current, current_pinned))?;
    crate::settings::save(&merge(current, snapshot.settings));
    crate::apps::save_pinned(&snapshot.pinned)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy() -> Settings {
        Settings {
            ai_alerts_sent: vec!["claude|5h|1".to_string()],
            quiet_until: Some(42),
            taskbar_state: Some(3),
            fahrenheit: true,
            ..Settings::default()
        }
    }

    #[test]
    fn take_clears_the_fields_of_this_run() {
        let snapshot = take(&busy(), &["a.exe".to_string()]);
        assert!(snapshot.settings.ai_alerts_sent.is_empty());
        assert_eq!(snapshot.settings.quiet_until, None);
        assert_eq!(snapshot.settings.taskbar_state, None);
        assert!(snapshot.settings.fahrenheit);
        assert_eq!(snapshot.pinned, vec!["a.exe".to_string()]);
        assert_eq!(snapshot.version, 1);
    }

    #[test]
    fn merge_keeps_the_fields_of_this_run() {
        let incoming = Settings { fahrenheit: false, rate_in_bits: true, ..Settings::default() };
        let merged = merge(&busy(), incoming);
        assert_eq!(merged.ai_alerts_sent, vec!["claude|5h|1".to_string()]);
        assert_eq!(merged.quiet_until, Some(42));
        assert_eq!(merged.taskbar_state, Some(3));
        assert!(!merged.fahrenheit);
        assert!(merged.rate_in_bits);
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("Bureau / 3 écrans").as_deref(), Some("Bureau _ 3 écrans.json"));
        assert_eq!(file_name("  ..  "), None);
        assert_eq!(file_name(""), None);
        assert_eq!(file_name("a<b>c|d?e*f:g\"h\\i").as_deref(), Some("a_b_c_d_e_f_g_h_i.json"));
        assert_eq!(file_name("nom. ").as_deref(), Some("nom.json"));
        let long = file_name(&"a".repeat(100)).unwrap();
        assert_eq!(long.len(), 60 + ".json".len());
    }

    #[test]
    fn export_names_carry_the_date() {
        assert_eq!(export_name(2026, 3, 9, 7, 5), "moorlet-2026-03-09-0705.json");
    }

    #[test]
    fn a_snapshot_survives_its_text() {
        let snapshot = take(&busy(), &["a.exe".to_string(), "shell:AppsFolder\\X".to_string()]);
        let text = serde_json::to_string_pretty(&snapshot).unwrap();
        let back = parse(&text).unwrap();
        assert_eq!(back.pinned, snapshot.pinned);
        assert!(back.settings.fahrenheit);
    }

    #[test]
    fn newer_or_foreign_files_are_refused() {
        assert!(parse("{\"version\": 2}").is_err());
        assert!(parse("{\"settings\": {}, \"pinned\": []}").is_err());
        assert!(parse("pas du json").is_err());
        assert!(parse("{\"version\": 1}").is_err());
        assert!(parse("{\"version\": 1, \"settings\": {}, \"pinned\": []}").is_ok());
    }

    #[test]
    fn the_process_to_wait_for_comes_from_the_command_line() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(after_pid(&args(&["moorlet.exe", "--after", "123"])), Some(123));
        assert_eq!(after_pid(&args(&["moorlet.exe"])), None);
        assert_eq!(after_pid(&args(&["moorlet.exe", "--after"])), None);
        assert_eq!(after_pid(&args(&["moorlet.exe", "--after", "x"])), None);
    }
}
