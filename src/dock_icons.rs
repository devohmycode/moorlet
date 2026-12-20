//! The icon series the dock can draw its applications with: a folder holding one `.ico` or `.png`
//! per application, named after it (`Chrome.ico`, `VSCode.png`); the pictures of a `PNG` folder
//! beside the `.ico` files are taken first. Each application finds its icon by its name, its executable or its package; the
//! user can choose another, or keep the application's own, from the dock's menu.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH};
use windows::core::*;

use crate::settings::Settings;

/// Where the series are looked for first: `Icones` in the user's Documents folder.
pub fn root() -> PathBuf {
    crate::profiles::documents_dir().join("Icones")
}

/// The name a series is shown by: its folder's.
pub fn series_name(dir: &str) -> String {
    Path::new(dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.to_string())
}

/// Names the applications are known by, mapped to the icon they take, for the names no rule
/// finds: the executables', the packages' and Windows' French names.
const ALIASES: &[(&str, &str)] = &[
    ("code", "VSCode"),
    ("visualstudiocode", "VSCode"),
    ("microsoftvisualstudiocode", "VSCode"),
    ("windowsterminal", "Terminal"),
    ("wt", "Terminal"),
    ("fileexplorer", "Explorer"),
    ("explorateurdefichiers", "Explorer"),
    ("explorateur", "Explorer"),
    ("parametres", "Settings"),
    ("immersivecontrolpanel", "Settings"),
    ("calculatrice", "Calculator"),
    ("windowscalculator", "Calculator"),
    ("calendrier", "Calendar"),
    ("horloge", "Clock"),
    ("windowsalarms", "Clock"),
    ("blocnotes", "Notepad"),
    ("windowsnotepad", "Notepad"),
    ("gestionnairedestaches", "TaskManager"),
    ("taskmgr", "TaskManager"),
    ("outilcapturedecran", "SnippingTool"),
    ("outildecapture", "SnippingTool"),
    ("screensketch", "SnippingTool"),
    ("courrier", "Mail"),
    ("meteo", "Weather"),
    ("bingweather", "Weather"),
    ("msedge", "Edge"),
    ("microsoftedge", "Edge"),
    ("winword", "Word"),
    ("powerpnt", "PowerPoint"),
    ("msaccess", "Access"),
    ("mspaint", "Paint"),
    ("cmd", "CommandPrompt"),
    ("invitedecommandes", "CommandPrompt"),
    ("pwsh", "PowerShell"),
    ("7zfm", "SevenZip"),
    ("7zip", "SevenZip"),
    ("windowsstore", "Store"),
    ("microsoftstore", "Store"),
    ("panneaudeconfiguration", "ControlPanel"),
    ("control", "ControlPanel"),
    ("regedit", "RegistryEditor"),
    ("editeurduregistre", "RegistryEditor"),
    ("lienavecvotretelephone", "PhoneLink"),
    ("yourphone", "PhoneLink"),
    ("pensebetes", "StickyNotes"),
    ("enregistreurvocal", "VoiceRecorder"),
    ("loupe", "Magnifier"),
    ("narrateur", "Narrator"),
    ("windowsfeedbackhub", "GetHelp"),
    ("obtenirdelaide", "GetHelp"),
    ("gamingapp", "Xbox"),
    ("lecteurmultimedia", "MusicPlayer"),
    ("zunemusic", "MusicPlayer"),
    ("zunevideo", "VideoPlayer"),
    ("vlcmediaplayer", "VLC"),
];

/// `text` in lower case, accents dropped, letters and digits only: "Bloc-notes" gives "blocnotes".
pub fn normalize(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).filter_map(fold).collect()
}

/// A lower-case letter or digit without its accent; none for anything else.
fn fold(c: char) -> Option<char> {
    let plain = match c {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ÿ' | 'ý' => 'y',
        c => c,
    };
    plain.is_alphanumeric().then_some(plain)
}

/// The words of `text`, normalized: "Google Chrome (64 bits)" gives google, chrome, 64, bits.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).map(normalize).filter(|w| !w.is_empty()).collect()
}

/// The icon among `names` for an application known by `candidates` (its shown name first): one
/// named like it, else the one an alias gives, else the longest run of its words (at least four
/// letters) that names one ("Google Chrome" takes Chrome).
pub fn pick(names: &[String], candidates: &[String]) -> Option<String> {
    let index: HashMap<String, &String> = names.iter().map(|n| (normalize(n), n)).collect();
    for c in candidates {
        if let Some(name) = index.get(&normalize(c)) {
            return Some((*name).clone());
        }
    }
    for c in candidates {
        let c = normalize(c);
        if let Some((_, icon)) = ALIASES.iter().find(|(alias, _)| *alias == c)
            && let Some(name) = index.get(&normalize(icon))
        {
            return Some((*name).clone());
        }
    }
    let mut best: Option<(usize, &String)> = None;
    for c in candidates {
        let w = words(c);
        for start in 0..w.len() {
            for end in start + 1..=w.len() {
                let span = w[start..end].concat();
                if span.len() >= 4
                    && let Some(name) = index.get(&span)
                    && best.is_none_or(|(len, _)| span.len() > len)
                {
                    best = Some((span.len(), name));
                }
            }
        }
    }
    best.map(|(_, name)| name.clone())
}

/// The names an application at `path` is known by: `shown` (its display name), then its package's
/// name ("Microsoft.WindowsTerminal_…!App" gives WindowsTerminal), its folder's or its file's.
fn candidates(path: &str, shown: &str) -> Vec<String> {
    let mut out = vec![shown.to_string()];
    if let Some(aumid) = crate::running::aumid_of(path) {
        let family = aumid.split(['_', '!']).next().unwrap_or(aumid);
        out.push(family.rsplit('.').next().unwrap_or(family).to_string());
        out.push(family.to_string());
    } else if let Some(stem) = Path::new(path.trim_end_matches('\\')).file_stem() {
        out.push(stem.to_string_lossy().into_owned());
    }
    out
}

/// The icons' names of series `dir`: its `.ico` files' and its `PNG` folder's pictures', sorted.
pub fn names(dir: &Path) -> Vec<String> {
    let stems = |folder: &Path, ext: &str| -> Vec<String> {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)))
            .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .collect()
    };
    let mut all = stems(dir, "ico");
    all.extend(stems(dir, "png"));
    all.extend(stems(&dir.join("PNG"), "png"));
    all.sort_by_key(|n| n.to_lowercase());
    all.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    all
}

/// Icon `name` of series `dir`: its picture (in the `PNG` folder, or beside the icons when the
/// series is a folder of pictures), sharper when the dock enlarges it, else its `.ico`.
pub(crate) fn file(dir: &Path, name: &str) -> Option<PathBuf> {
    [dir.join("PNG").join(format!("{name}.png")), dir.join(format!("{name}.png")), dir.join(format!("{name}.ico"))]
        .into_iter()
        .find(|p| p.is_file())
}

/// The picture the dock draws the application at `path` (shown as `shown`) with, or none for its
/// own icon: the user's choice first, else the series' icon named like it.
pub fn picture(settings: &Settings, path: &str, shown: &str) -> Option<PathBuf> {
    let series = settings.dock_series.as_deref().map(Path::new);
    match settings.dock_icon_choices.get(&path.to_lowercase()) {
        Some(choice) if choice.is_empty() => None,
        Some(choice) if choice.contains(['\\', '/']) => Some(PathBuf::from(choice)).filter(|p| p.is_file()),
        Some(name) => file(series?, name),
        None => {
            let series = series?;
            file(series, &pick(&names(series), &candidates(path, shown))?)
        }
    }
}

/// What to keep for a picture the user picked: its name when it belongs to the series (so that
/// another series draws its own), else its full path.
pub fn choice_for(settings: &Settings, picked: &Path) -> String {
    let parent = picked.parent().map(|p| p.to_string_lossy().trim_end_matches('\\').to_lowercase());
    let in_series = settings.dock_series.as_deref().is_some_and(|dir| {
        let dir = dir.trim_end_matches('\\').to_lowercase();
        parent.as_deref().is_some_and(|p| p == dir || p == format!("{dir}\\png"))
    });
    match picked.file_stem() {
        Some(stem) if in_series => stem.to_string_lossy().into_owned(),
        _ => picked.to_string_lossy().into_owned(),
    }
}

/// The pixels of picture `file` (a PNG or an icon), `px` pixels at most.
pub fn pixels(file: &Path, px: i32) -> Result<(Vec<u8>, i32, i32)> {
    if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        let bytes = std::fs::read(file).map_err(|e| Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()))?;
        crate::icons::png_pixels(&bytes, px)
    } else {
        crate::icons::shell_icon_pixels(&file.to_string_lossy(), px)
    }
}

/// Windows' file picker for an icon or a picture, starting in `start`; the file chosen, or None.
pub fn pick_picture(owner: HWND, start: Option<&Path>) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog.SetOptions(options | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST).ok()?;
        let _ = dialog.SetTitle(w!("Icône de l’application dans le dock"));
        let types = [COMDLG_FILTERSPEC { pszName: w!("Icônes et images"), pszSpec: w!("*.ico;*.png") }];
        let _ = dialog.SetFileTypes(&types);
        if let Some(start) = start
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None)
        {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(owner)).ok()?;
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series() -> Vec<String> {
        ["Chrome", "Edge", "Explorer", "Notepad", "SevenZip", "Steam", "Terminal", "VisualStudio", "VSCode", "EpicGames", "Games", "WindowsPowerShell", "PowerShell"]
            .map(String::from)
            .to_vec()
    }

    fn of(candidates: &[&str]) -> Option<String> {
        pick(&series(), &candidates.iter().map(|c| c.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn takes_the_icon_named_like_the_application() {
        assert_eq!(of(&["Steam", "steam"]).as_deref(), Some("Steam"));
        assert_eq!(of(&["Windows PowerShell", "powershell"]).as_deref(), Some("WindowsPowerShell"));
    }

    #[test]
    fn takes_an_alias_before_the_words() {
        // "Visual Studio" is a run of its words: the alias must win.
        assert_eq!(of(&["Visual Studio Code", "Code"]).as_deref(), Some("VSCode"));
        assert_eq!(of(&["Terminal", "WindowsTerminal", "Microsoft.WindowsTerminal"]).as_deref(), Some("Terminal"));
        assert_eq!(of(&["Explorateur de fichiers", "explorer"]).as_deref(), Some("Explorer"));
        assert_eq!(of(&["Bloc-notes", "Notepad"]).as_deref(), Some("Notepad"));
    }

    #[test]
    fn takes_the_longest_run_of_words() {
        assert_eq!(of(&["Google Chrome", "chrome_proxy"]).as_deref(), Some("Chrome"));
        assert_eq!(of(&["Epic Games Launcher", "EpicGamesLauncher"]).as_deref(), Some("EpicGames"));
        assert_eq!(of(&["Microsoft Edge", "msedge"]).as_deref(), Some("Edge"));
    }

    #[test]
    fn leaves_an_unknown_application_alone() {
        assert_eq!(of(&["Blender 4.2", "blender"]), None);
    }

    /// A new empty folder of its own under the temporary folder.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("moorlet-series-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("PNG")).unwrap();
        dir
    }

    #[test]
    fn reads_a_folder_of_icons_of_pictures_or_both() {
        let icons = folder("ico");
        std::fs::write(icons.join("Chrome.ico"), b"").unwrap();
        assert_eq!(names(&icons), ["Chrome"]);
        assert_eq!(file(&icons, "Chrome"), Some(icons.join("Chrome.ico")));

        let pictures = folder("png");
        std::fs::write(pictures.join("Chrome.png"), b"").unwrap();
        assert_eq!(names(&pictures), ["Chrome"]);
        assert_eq!(file(&pictures, "Chrome"), Some(pictures.join("Chrome.png")));

        // Both: the PNG folder's picture is taken over the icon.
        let both = folder("both");
        std::fs::write(both.join("Chrome.ico"), b"").unwrap();
        std::fs::write(both.join("PNG").join("Chrome.png"), b"").unwrap();
        assert_eq!(names(&both), ["Chrome"]);
        assert_eq!(file(&both, "Chrome"), Some(both.join("PNG").join("Chrome.png")));

        for dir in [icons, pictures, both] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn normalizes_accents_and_signs() {
        assert_eq!(normalize("Paramètres"), "parametres");
        assert_eq!(normalize("7-Zip File Manager"), "7zipfilemanager");
    }
}
