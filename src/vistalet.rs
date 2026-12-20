//! Vistalet themes: each brings a series of application icons for the dock, its wallpapers, and
//! the look of the dock and of the bar (glass, blur, tint). They are published in the Vistalet
//! repository on GitHub: its `catalog.json` lists them (name, icons, wallpapers, look, size,
//! SHA-256, download address, previews); each theme is a ZIP attached to its `themes` release.
//!
//! Everything is read on threads of its own; the catalogue window hears of each change through
//! `vistalet_window::changed`. A theme is downloaded from GitHub's hosts only (each redirection is
//! checked), compared with its published SHA-256, checked before extraction (see `archive`), then
//! extracted into `%LOCALAPPDATA%\Moorlet\themes\<theme>`, with its catalogue entry beside it so
//! that it can be applied without the catalogue.
//!
//! For a trial before publishing, `MOORLET_THEME_CATALOG` may name a local copy of the repository:
//! the catalogue, the previews and the packs (in its `dist` folder) are then read from there.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{DWPOS_FILL, DesktopWallpaper, IDesktopWallpaper};
use windows::core::{HSTRING, PCWSTR};

use crate::{activities, archive, update, vistalet_window};

const REPOSITORY: &str = "devohmycode/Vistalet";
const RAW_HOST: &str = "raw.githubusercontent.com";
/// The hosts the catalogue, its previews and its themes may come from.
const HOSTS: [&str; 4] = [RAW_HOST, "github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];
const CATALOG_LIMIT: usize = 2 << 20;
const PREVIEW_LIMIT: usize = 4 << 20;
const PACK_LIMIT: usize = 1 << 30;
/// Written into a theme's folder once it is whole: its catalogue entry. A folder without it is
/// not a theme.
const MARKER: &str = ".theme.json";

/// A theme of the catalogue.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Theme {
    /// Its style's folder name, which names its folder here.
    pub id: String,
    pub name: String,
    pub icons: u32,
    #[serde(default)]
    pub wallpapers: Vec<Wallpaper>,
    #[serde(default)]
    pub look: Option<Look>,
    /// The ZIP's size, in bytes.
    pub size: u64,
    pub sha256: String,
    pub url: String,
    /// The icons' preview's path in the repository.
    pub preview: String,
}

/// A wallpaper of a theme: one picture per screen size.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Wallpaper {
    pub name: String,
    pub title: String,
    pub files: Vec<WallpaperFile>,
    /// Its thumbnail's path in the repository.
    pub thumb: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct WallpaperFile {
    /// Its path in the theme's folder (`wallpapers/<name>-2560x1440.png`).
    pub file: String,
    pub width: u32,
    pub height: u32,
}

/// A theme's look: the tint, and the bar's and the dock's glass. What it leaves out stays as it is.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Look {
    pub tint: Option<String>,
    pub bar: Option<Glass>,
    pub dock: Option<Glass>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Glass {
    /// From 0, the most transparent, to 4, opaque.
    pub glass: Option<u8>,
    pub blur: Option<bool>,
}

#[derive(Deserialize)]
struct Catalog {
    themes: Vec<Theme>,
}

/// What a theme is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Being downloaded: the share received, when the size is known.
    Downloading(Option<f32>),
    Extracting,
    /// The last attempt failed, for this reason.
    Failed(String),
}

/// The catalogue as the window shows it.
#[derive(Clone, Default)]
pub struct View {
    /// None while it loads the first time; else the themes, or why they could not be read.
    pub themes: Option<Result<Vec<Theme>, String>>,
    pub steps: HashMap<String, Step>,
    /// The previews' pictures: a theme's icons by its id, a wallpaper's thumbnail by `thumb_key`.
    pub previews: HashMap<String, Arc<Vec<u8>>>,
}

/// The key of wallpaper `n` of theme `id` among the previews.
pub fn thumb_key(id: &str, n: usize) -> String {
    format!("{id}#{n}")
}

static STATE: Mutex<Option<View>> = Mutex::new(None);

fn with_state<T>(f: impl FnOnce(&mut View) -> T) -> T {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(state.get_or_insert_with(View::default))
}

/// The catalogue now.
pub fn view() -> View {
    with_state(|v| v.clone())
}

/// Where the themes are extracted: `%LOCALAPPDATA%\Moorlet\themes`.
pub fn themes_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("Moorlet").join("themes")
}

/// A theme's name may name a folder: letters, digits, '-' and '_' only.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The folder of theme `id`.
pub fn theme_dir(id: &str) -> PathBuf {
    themes_dir().join(id)
}

/// Whether theme `id` is here, whole.
pub fn is_downloaded(id: &str) -> bool {
    valid_id(id) && theme_dir(id).join(MARKER).is_file()
}

/// The catalogue entry kept with downloaded theme `id`.
pub fn local(id: &str) -> Option<Theme> {
    if !valid_id(id) {
        return None;
    }
    let text = std::fs::read(theme_dir(id).join(MARKER)).ok()?;
    serde_json::from_slice(&text).ok()
}

/// The local copy of the repository named by `MOORLET_THEME_CATALOG`, if any.
fn local_repository() -> Option<PathBuf> {
    std::env::var_os("MOORLET_THEME_CATALOG").map(PathBuf::from).filter(|p| p.is_dir())
}

/// A file of the repository (`catalog.json`, a preview), from GitHub or the local copy.
fn repository_file(path: &str, limit: usize) -> Result<Vec<u8>, String> {
    if let Some(dir) = local_repository() {
        return std::fs::read(dir.join(path)).map_err(|e| e.to_string());
    }
    let url = format!("https://{RAW_HOST}/{REPOSITORY}/main/{path}");
    update::download_from(&url, &HOSTS, limit, &mut |_, _| {})
}

/// Whether a path inside a theme stays inside it: relative, without `..` or a drive.
fn safe_path(path: &str) -> bool {
    let p = path.replace('\\', "/");
    !p.is_empty() && !p.starts_with('/') && !p.contains(':') && !p.split('/').any(|part| part == "..")
}

/// The themes in `json`: those whose name may name a folder and whose files stay inside it.
fn parse(json: &[u8]) -> Result<Vec<Theme>, String> {
    let catalog: Catalog = serde_json::from_slice(json).map_err(|_| "catalogue illisible".to_string())?;
    Ok(catalog
        .themes
        .into_iter()
        .filter(|t| valid_id(&t.id) && t.wallpapers.iter().all(|w| w.files.iter().all(|f| safe_path(&f.file))))
        .collect())
}

/// Reads the catalogue again, then the previews not yet read, in the background.
pub fn load() {
    std::thread::spawn(|| {
        let themes = repository_file("catalog.json", CATALOG_LIMIT).and_then(|json| parse(&json));
        let wanted: Vec<Theme> = themes.clone().unwrap_or_default();
        with_state(|v| {
            // A failure keeps the themes read before, if any.
            if themes.is_ok() || !matches!(v.themes, Some(Ok(_))) {
                v.themes = Some(themes);
            }
        });
        vistalet_window::changed();
        for theme in wanted {
            let pictures = std::iter::once((theme.id.clone(), theme.preview.clone()))
                .chain(theme.wallpapers.iter().enumerate().map(|(n, w)| (thumb_key(&theme.id, n), w.thumb.clone())));
            for (key, path) in pictures {
                if with_state(|v| v.previews.contains_key(&key)) {
                    continue;
                }
                if let Ok(picture) = repository_file(&path, PREVIEW_LIMIT) {
                    with_state(|v| v.previews.insert(key, Arc::new(picture)));
                    vistalet_window::changed();
                }
            }
        }
    });
}

fn set_step(id: &str, step: Option<Step>) {
    with_state(|v| match step {
        Some(s) => v.steps.insert(id.to_string(), s),
        None => v.steps.remove(id),
    });
    vistalet_window::changed();
}

/// Whether theme `id` is being downloaded or extracted.
pub fn busy(id: &str) -> bool {
    with_state(|v| matches!(v.steps.get(id), Some(Step::Downloading(_) | Step::Extracting)))
}

/// Downloads, checks and extracts `theme` in the background.
pub fn download(theme: Theme) {
    if !valid_id(&theme.id) || busy(&theme.id) {
        return;
    }
    set_step(&theme.id, Some(Step::Downloading(None)));
    std::thread::spawn(move || {
        let handle = activities::start("Thèmes", &format!("Thème « {} »", theme.name), false);
        let result = fetch(&theme, &handle);
        set_step(&theme.id, result.as_ref().err().map(|e| Step::Failed(e.clone())));
        handle.finish(result.map(|_| "Téléchargé".to_string()));
    });
}

fn fetch(theme: &Theme, handle: &activities::Handle) -> Result<(), String> {
    let id = &theme.id;
    let mut last = -1i32;
    let mut progress = |got: u64, total: Option<u64>| {
        let share = total.filter(|t| *t > 0).map(|t| (got as f32 / t as f32).min(1.0));
        // Told at each percent only: the window is drawn again each time.
        let percent = share.map(|s| (s * 100.0) as i32).unwrap_or(-1);
        if percent != last {
            last = percent;
            handle.progress(share, "Téléchargement");
            set_step(id, Some(Step::Downloading(share)));
        }
    };
    let bytes = match local_repository() {
        Some(dir) => {
            let file = theme.url.rsplit('/').next().unwrap_or_default();
            std::fs::read(dir.join("dist").join(file)).map_err(|e| e.to_string())?
        }
        None => update::download_from(&theme.url, &HOSTS, PACK_LIMIT, &mut progress)?,
    };
    if update::sha256(&bytes).map(|h| update::hex(&h)).as_deref() != Some(theme.sha256.to_ascii_lowercase().as_str()) {
        return Err("empreinte différente".into());
    }

    set_step(id, Some(Step::Extracting));
    handle.progress(None, "Extraction");
    let root = themes_dir();
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let zip = root.join(format!(".{id}.zip"));
    let partial = root.join(format!(".{id}.partial"));
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::write(&zip, &bytes).map_err(|e| e.to_string())?;
    let extracted = std::fs::create_dir_all(&partial)
        .map_err(|e| e.to_string())
        .and_then(|_| archive::extract_into(&zip, &partial, handle))
        .and_then(|_| {
            let entry = serde_json::to_vec_pretty(theme).map_err(|e| e.to_string())?;
            std::fs::write(partial.join(MARKER), entry).map_err(|e| e.to_string())
        });
    let _ = std::fs::remove_file(&zip);
    if let Err(e) = extracted {
        let _ = std::fs::remove_dir_all(&partial);
        return Err(e);
    }
    // The theme replaces the one already here, if any, at once.
    let dest = theme_dir(id);
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&partial, &dest).map_err(|e| e.to_string())
}

/// Deletes theme `id` from this PC.
pub fn delete(id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err("nom de thème refusé".into());
    }
    let dir = theme_dir(id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    set_step(id, None);
    Ok(())
}

/// Whether `series` (the dock's) is theme `id`'s folder.
pub fn is_series(series: Option<&str>, id: &str) -> bool {
    let dir = theme_dir(id);
    series.is_some_and(|s| Path::new(s) == dir.as_path() || s.trim_end_matches('\\').eq_ignore_ascii_case(&dir.to_string_lossy()))
}

/// Of `files`, the one for a screen `width` x `height`: the nearest shape, then the nearest size.
pub fn best_file(files: &[WallpaperFile], width: i32, height: i32) -> Option<&WallpaperFile> {
    let ratio = width as f32 / height.max(1) as f32;
    files.iter().min_by(|a, b| {
        let key = |f: &WallpaperFile| {
            let shape = ((f.width as f32 / f.height.max(1) as f32) - ratio).abs();
            let size = (f.width as i64 * f.height as i64 - width as i64 * height as i64).abs();
            ((shape * 1000.0) as i64, size)
        };
        key(a).cmp(&key(b))
    })
}

/// Puts wallpaper `wallpaper` of the theme in folder `dir` on every screen, each with the picture
/// made for its size, filling it.
pub fn set_wallpaper(dir: &Path, wallpaper: &Wallpaper) -> Result<(), String> {
    unsafe {
        let desktop: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL).map_err(|e| e.message())?;
        let count = desktop.GetMonitorDevicePathCount().map_err(|e| e.message())?;
        let _ = desktop.SetPosition(DWPOS_FILL);
        for i in 0..count {
            let Ok(id) = desktop.GetMonitorDevicePathAt(i) else { continue };
            let rect = desktop.GetMonitorRECT(PCWSTR(id.0));
            if let Ok(r) = rect
                && let Some(file) = best_file(&wallpaper.files, r.right - r.left, r.bottom - r.top)
                && safe_path(&file.file)
            {
                let path = dir.join(&file.file);
                if path.is_file() {
                    desktop.SetWallpaper(PCWSTR(id.0), &HSTRING::from(path.as_os_str())).map_err(|e| e.message())?;
                }
            }
            CoTaskMemFree(Some(id.0 as *const _));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(w: u32, h: u32) -> WallpaperFile {
        WallpaperFile { file: format!("wallpapers/x-{w}x{h}.png"), width: w, height: h }
    }

    #[test]
    fn reads_a_catalogue_and_drops_unsafe_names() {
        let json = br#"{"version":2,"themes":[
            {"id":"obsidian","name":"Obsidian","icons":289,"size":10,"sha256":"ab","url":"https://github.com/x/y/releases/download/themes/obsidian.zip","preview":"previews/obsidian.png",
             "wallpapers":[{"name":"","title":"Obsidian","files":[{"file":"wallpapers/2560x1440.png","width":2560,"height":1440}],"thumb":"previews/obsidian-wall-0.jpg"}],
             "look":{"tint":"dark","bar":{"glass":1,"blur":true},"dock":{"glass":2,"blur":false}}},
            {"id":"..\\evil","name":"Evil","icons":1,"size":1,"sha256":"ab","url":"u","preview":"p"},
            {"id":"escape","name":"Escape","icons":1,"size":1,"sha256":"ab","url":"u","preview":"p",
             "wallpapers":[{"name":"","title":"x","files":[{"file":"../../x.png","width":1,"height":1}],"thumb":"t"}]}
        ]}"#;
        let themes = parse(json).unwrap();
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].wallpapers[0].files[0].width, 2560);
        assert_eq!(themes[0].look.as_ref().and_then(|l| l.dock.as_ref()).and_then(|d| d.glass), Some(2));
        assert!(parse(b"not json").is_err());
    }

    #[test]
    fn accepts_only_folder_names() {
        assert!(valid_id("longshadow-vernis"));
        assert!(!valid_id(""));
        assert!(!valid_id("a/b"));
        assert!(!valid_id(".."));
        assert!(!valid_id("C:"));
    }

    #[test]
    fn picks_the_wallpaper_made_for_the_screen() {
        let files = [file(2560, 1440), file(2560, 1600), file(1920, 1080)];
        assert_eq!(best_file(&files, 2560, 1440).map(|f| f.height), Some(1440));
        assert_eq!(best_file(&files, 1920, 1200).map(|f| f.height), Some(1600));
        assert_eq!(best_file(&files, 1920, 1080).map(|f| f.width), Some(1920));
        assert_eq!(best_file(&files, 3840, 2160).map(|f| f.width), Some(2560));
        assert!(best_file(&[], 1, 1).is_none());
    }
}
