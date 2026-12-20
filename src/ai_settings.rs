//! The AI services' settings, in the logo panel's "Fournisseurs d'IA" pages: which services show,
//! in what order, in what colour, and the other accounts (profiles) of Claude Code, Codex, Grok,
//! Copilot, Cursor and Droid, each read from a folder of its own. Antigravity has none: its
//! sign-in is a single Windows credential, not a folder.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH};
use windows::core::*;

use crate::{APP, ai, bar, brands, panel, settings};

/// The list of services.
pub const PAGE_LIST: usize = 3;
/// A service's page: this plus its index in `entries`.
pub const PAGE_ENTRY: usize = 20;

/// A colour swatch: this plus 16 times the entry's index plus the swatch's (0: its brand's).
const COLOUR: usize = 10_000;
/// Each of these plus the entry's index (under 100).
const HUE: usize = 11_000;
const SATURATION: usize = 11_100;
const LIGHTNESS: usize = 11_200;
const HEX: usize = 11_300;
const SHOW: usize = 11_400;
const UP: usize = 11_500;
const DOWN: usize = 11_600;
const ADD: usize = 11_700;
const RENAME: usize = 11_800;
const FOLDER: usize = 11_900;
const DELETE: usize = 12_000;
/// The profile name field's Enter.
const NAME: usize = 12_100;

/// Whether a command or switch belongs to these pages.
pub fn owns(id: usize) -> bool {
    (COLOUR..=NAME).contains(&id)
}

/// The colours offered, after the brand's own.
const SWATCHES: [u32; 9] = [0xF97316, 0xF59E0B, 0xEAB308, 0x22C55E, 0x14B8A6, 0x0EA5E9, 0x3B82F6, 0x8B5CF6, 0xEC4899];

/// A service or a profile, as the pages list it.
pub struct Entry {
    pub key: String,
    pub name: String,
    pub mark: char,
    /// The service's key (its own for a service).
    pub service: String,
    /// Its index in `ai_profiles`, for a profile.
    pub profile: Option<usize>,
}

/// The services, then the profiles, in a fixed order: page and command numbers point into it.
pub fn entries(s: &settings::Settings) -> Vec<Entry> {
    let services = [("claude", "Claude Code", brands::CLAUDE), ("codex", "Codex", brands::CODEX)].into_iter().chain(ai::OTHERS);
    let mut all: Vec<Entry> = services
        .map(|(key, name, mark)| Entry { key: key.into(), name: name.into(), mark, service: key.into(), profile: None })
        .collect();
    for (n, p) in s.ai_profiles.iter().enumerate() {
        let service = all.iter().find(|e| e.key == p.service).map(|e| e.name.clone()).unwrap_or_default();
        all.push(Entry {
            key: p.key.clone(),
            name: format!("{service} · {}", p.name),
            mark: brands::profile_mark(n),
            service: p.service.clone(),
            profile: Some(n),
        });
    }
    all
}

/// The entries' keys in the order they show: as chosen, then the others in their fixed order.
pub fn display_order(s: &settings::Settings) -> Vec<String> {
    let mut keys: Vec<String> = entries(s).into_iter().map(|e| e.key).collect();
    let rank = |key: &String| s.ai_order.iter().position(|k| k == key).unwrap_or(usize::MAX);
    keys.sort_by_key(rank);
    keys
}

/// Hands the settings to the readers, the bar and the marks: profiles, colours, hidden services
/// and order.
pub fn apply(s: &settings::Settings) {
    let all = entries(s);
    brands::set_aliases(
        all.iter()
            .filter(|e| e.profile.is_some())
            .filter_map(|e| Some((e.mark, all.iter().find(|b| b.key == e.service)?.mark)))
            .collect(),
    );
    ai::set_profiles(
        all.iter()
            .filter_map(|e| {
                let p = &s.ai_profiles[e.profile?];
                Some(ai::Profile { key: e.key.clone(), service: e.service.clone(), name: e.name.clone(), mark: e.mark, dir: PathBuf::from(&p.dir) })
            })
            .collect(),
    );
    brands::set_chosen(all.iter().filter_map(|e| Some((e.mark, *s.brand_colours.get(&e.key)?))).collect());
    ai::set_hidden(s.ai_hidden.clone());
    ai::set_order(display_order(s));
}

/// The settings now.
fn options() -> settings::Settings {
    APP.with(|app| app.try_borrow().ok().and_then(|a| a.as_ref().map(|a| a.settings.clone()))).unwrap_or_default()
}

/// Changes the settings, keeps them, applies them and redraws the bar.
fn change(edit: impl FnOnce(&mut settings::Settings)) {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            edit(&mut app.settings);
            settings::save(&app.settings);
            apply(&app.settings);
        }
    });
    crate::refresh_bar(true);
}

/// Hides the service with key `key` from the bar and stops reading it (shown again from the
/// services' list).
pub fn hide_service(key: &str) {
    change(|s| {
        if !s.ai_hidden.iter().any(|k| k == key) {
            s.ai_hidden.push(key.to_string());
        }
    });
}

/// The services' list, in the order they show.
pub fn list_page(s: &settings::Settings) -> panel::Page {
    let all = entries(s);
    let mut rows = vec![panel::Row::Note("Dans l'ordre d'affichage".to_string())];
    for key in display_order(s) {
        let Some((i, e)) = all.iter().enumerate().find(|(_, e)| e.key == key) else { continue };
        let hidden = if s.ai_hidden.contains(&e.key) { " (masqué)" } else { "" };
        rows.push(panel::Row::Page { page: PAGE_ENTRY + i, glyph: Some(e.mark), text: format!("{}{hidden}", e.name) });
    }
    panel::Page { title: Some("Fournisseurs d'IA".to_string()), rows }
}

/// A service's or a profile's page: shown or not, its place, its colour, and its profiles or its
/// folder.
pub fn entry_page(s: &settings::Settings, i: usize) -> panel::Page {
    let all = entries(s);
    let Some(e) = all.get(i) else { return panel::Page { title: None, rows: Vec::new() } };
    let mut rows = vec![
        panel::Row::Toggle { id: SHOW + i, glyph: Some(e.mark), text: "Afficher".to_string(), on: !s.ai_hidden.contains(&e.key) },
        panel::Row::Action { id: UP + i, glyph: Some('\u{E70E}'), text: "Monter".to_string() },
        panel::Row::Action { id: DOWN + i, glyph: Some('\u{E70D}'), text: "Descendre".to_string() },
        panel::Row::Separator,
        panel::Row::Section("Couleur".to_string()),
    ];
    // The swatches: the brand's colour, then the others; the one in use is checked.
    let chosen = s.brand_colours.get(&e.key).copied();
    let own = brands::brand(e.mark, true).unwrap_or(0xFFFFFF);
    let swatches: Vec<panel::Button> = std::iter::once((own, chosen.is_none()))
        .chain(SWATCHES.iter().map(|&c| (c, chosen == Some(c))))
        .enumerate()
        .map(|(k, (value, on))| panel::Button { id: COLOUR + i * 16 + k, glyph: ' ', primary: on, colour: Some(brands::rgb(value)) })
        .collect();
    rows.extend(swatches.chunks(5).map(|line| panel::Row::Buttons(line.iter().map(|b| panel::Button { ..*b }).collect())));
    rows.push(panel::Row::Note("Le premier rond est la couleur de la marque".to_string()));
    // A colour of one's own: hue, saturation and lightness, or its code.
    let now = chosen.unwrap_or(own);
    let (h, sat, l) = to_hsl(now);
    rows.push(panel::Row::Slider { id: HUE + i, glyph: Some('\u{E790}'), value: h / 360.0, range: Some((0.0, 360.0, " °")), label: None });
    rows.push(panel::Row::Slider { id: SATURATION + i, glyph: Some('\u{E7A1}'), value: sat, range: Some((0.0, 100.0, " %")), label: None });
    rows.push(panel::Row::Slider { id: LIGHTNESS + i, glyph: Some('\u{E706}'), value: l, range: Some((0.0, 100.0, " %")), label: None });
    rows.push(panel::Row::Input { id: HEX + i, placeholder: "#RRGGBB".to_string(), value: format!("#{now:06X}") });
    rows.push(panel::Row::Note("Entrée pour appliquer le code".to_string()));

    match e.profile {
        Some(n) => {
            let p = &s.ai_profiles[n];
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Section("Profil".to_string()));
            rows.push(panel::Row::Note(p.dir.clone()));
            if !signed_in(&p.service, Path::new(&p.dir)) {
                rows.push(panel::Row::Note("Aucune connexion trouvée dans ce dossier".to_string()));
            }
            rows.push(panel::Row::Command { id: RENAME + i, glyph: Some('\u{E8AC}'), text: "Renommer…".to_string(), detail: None });
            rows.push(panel::Row::Command { id: FOLDER + i, glyph: Some('\u{E8B7}'), text: "Changer de dossier…".to_string(), detail: None });
            rows.push(panel::Row::Command { id: DELETE + i, glyph: Some('\u{E74D}'), text: "Supprimer ce profil".to_string(), detail: None });
        }
        None if profile_file(&e.key).is_some() => {
            rows.push(panel::Row::Separator);
            rows.push(panel::Row::Section("Profils".to_string()));
            rows.push(panel::Row::Command { id: ADD + i, glyph: Some('\u{E710}'), text: "Ajouter un profil…".to_string(), detail: None });
            rows.push(panel::Row::Note(format!("Un autre compte : {}", folder_hint(&e.key))));
        }
        None => {}
    }
    panel::Page { title: Some(e.name.clone()), rows }
}

/// The files a service keeps its sign-in in, in its folder; None for a service without profiles.
fn profile_file(service: &str) -> Option<&'static [&'static str]> {
    ai::PROFILE_SERVICES.iter().find(|(key, _)| *key == service).map(|(_, files)| *files)
}

/// Which folder a profile of the service is: the one its tool is pointed to.
fn folder_hint(service: &str) -> &'static str {
    match service {
        "claude" => "le dossier que CLAUDE_CONFIG_DIR désigne",
        "codex" => "le dossier que CODEX_HOME désigne",
        "grok" => "le dossier que GROK_HOME désigne",
        "copilot" => "le dossier que COPILOT_HOME ou GH_CONFIG_DIR désigne",
        "droid" => "un dossier .factory, ou celui que FACTORY_HOME_OVERRIDE désigne",
        _ => "le dossier de données lancé avec --user-data-dir",
    }
}

fn signed_in(service: &str, dir: &Path) -> bool {
    profile_file(service).is_some_and(|files| files.iter().any(|file| dir.join(file).is_file()))
}

/// A switch, a slider, a swatch or a move: acts without closing the panel.
pub fn toggle(id: usize) {
    let s = options();
    let all = entries(&s);
    let entry = |base: usize| all.get(id - base).map(|e| e.key.clone());
    match id {
        COLOUR..HUE => {
            let (i, k) = ((id - COLOUR) / 16, (id - COLOUR) % 16);
            if let Some(e) = all.get(i) {
                let value = if k == 0 { None } else { SWATCHES.get(k - 1).copied() };
                set_colour(&e.key, value);
            }
        }
        HUE..SATURATION | SATURATION..LIGHTNESS | LIGHTNESS..HEX => {
            let (base, part) = if id < SATURATION { (HUE, 0) } else if id < LIGHTNESS { (SATURATION, 1) } else { (LIGHTNESS, 2) };
            let Some(e) = all.get(id - base) else { return };
            let now = s.brand_colours.get(&e.key).copied().or_else(|| brands::brand(e.mark, true)).unwrap_or(0xFFFFFF);
            let (mut h, mut sat, mut l) = to_hsl(now);
            let level = panel::slid();
            match part {
                0 => h = level * 360.0,
                1 => sat = level,
                _ => l = level,
            }
            set_colour(&e.key, Some(from_hsl(h, sat, l)));
        }
        SHOW..UP => {
            if let Some(key) = entry(SHOW) {
                change(|s| match s.ai_hidden.iter().position(|k| *k == key) {
                    Some(at) => {
                        s.ai_hidden.remove(at);
                    }
                    None => s.ai_hidden.push(key),
                });
            }
        }
        UP..ADD => {
            let (base, step) = if id < DOWN { (UP, -1) } else { (DOWN, 1) };
            if let Some(key) = entry(base) {
                change(|s| {
                    let mut order = display_order(s);
                    if let Some(at) = order.iter().position(|k| *k == key) {
                        let to = at as isize + step;
                        if (0..order.len() as isize).contains(&to) {
                            order.swap(at, to as usize);
                        }
                    }
                    s.ai_order = order;
                });
            }
        }
        _ => {}
    }
}

fn set_colour(key: &str, value: Option<u32>) {
    change(|s| match value {
        Some(v) => {
            s.brand_colours.insert(key.to_string(), v);
        }
        None => {
            s.brand_colours.remove(key);
        }
    });
}

/// A command that closed the panel: a colour code, or a profile to add, rename, move or delete.
pub fn picked(hwnd: HWND, id: usize) {
    let s = options();
    let all = entries(&s);
    match id {
        HEX..SHOW => {
            if let (Some(e), Some(value)) = (all.get(id - HEX), parse_hex(&panel::typed())) {
                set_colour(&e.key, Some(value));
            }
        }
        ADD..RENAME => {
            if let Some(e) = all.get(id - ADD) {
                add_profile(hwnd, &e.key, &e.name);
            }
        }
        RENAME..FOLDER => {
            let Some(n) = all.get(id - RENAME).and_then(|e| e.profile) else { return };
            if let Some(name) = ask_name(hwnd, "Renommer le profil", s.ai_profiles[n].name.clone()) {
                change(|s| s.ai_profiles[n].name = name);
            }
        }
        FOLDER..DELETE => {
            let Some(n) = all.get(id - FOLDER).and_then(|e| e.profile) else { return };
            if let Some(dir) = pick_folder(hwnd, Some(Path::new(&s.ai_profiles[n].dir)), "Dossier du profil") {
                change(|s| s.ai_profiles[n].dir = dir.to_string_lossy().into_owned());
            }
        }
        DELETE..NAME => {
            let Some(e) = all.get(id - DELETE) else { return };
            let Some(n) = e.profile else { return };
            let key = e.key.clone();
            change(|s| {
                s.ai_profiles.remove(n);
                s.brand_colours.remove(&key);
                s.ai_hidden.retain(|k| *k != key);
                s.ai_order.retain(|k| *k != key);
            });
        }
        _ => {}
    }
}

/// Adds a profile of `service`: its folder, from a folder picker, then its name; it gets a colour
/// no other service uses.
fn add_profile(hwnd: HWND, service: &str, service_name: &str) {
    let start = std::env::var("USERPROFILE").map(PathBuf::from).ok();
    let Some(dir) = pick_folder(hwnd, start.as_deref(), "Dossier du profil") else { return };
    let suggested = dir.file_name().map(|n| n.to_string_lossy().trim_start_matches('.').to_string()).unwrap_or_default();
    let Some(name) = ask_name(hwnd, &format!("Nouveau profil {service_name}"), suggested) else { return };
    change(|s| {
        let number = s.ai_profiles.iter().filter_map(|p| p.key.split('#').nth(1)?.parse::<u32>().ok()).max().unwrap_or(1) + 1;
        let key = format!("{service}#{number}");
        let used: Vec<u32> = s.brand_colours.values().copied().collect();
        if let Some(&colour) = SWATCHES.iter().find(|c| !used.contains(c)) {
            s.brand_colours.insert(key.clone(), colour);
        }
        s.ai_profiles.push(settings::AiProfile { key, service: service.to_string(), name, dir: dir.to_string_lossy().into_owned() });
    });
}

/// Asks for a profile's name in a panel; None when left empty or cancelled.
fn ask_name(hwnd: HWND, title: &str, initial: String) -> Option<String> {
    let mut build = |_: usize| panel::Page {
        title: None,
        rows: vec![
            panel::Row::Section(title.to_string()),
            panel::Row::Input { id: NAME, placeholder: "Nom du profil".to_string(), value: initial.clone() },
            panel::Row::Note("Entrée pour valider, Échap pour annuler".to_string()),
        ],
    };
    if crate::bar_panel(hwnd, bar::Item::Logo, &mut build, &mut |_| {}) != NAME {
        return None;
    }
    let name = panel::typed().trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// Windows' folder picker, titled `title` and starting in `start`; the folder chosen, or None.
pub(crate) fn pick_folder(owner: HWND, start: Option<&Path>, title: &str) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from(title));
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

/// A colour (0xRRGGBB) as hue (0 to 360), saturation and lightness (0 to 1).
fn to_hsl(value: u32) -> (f32, f32, f32) {
    let (r, g, b) = (((value >> 16) & 0xFF) as f32 / 255.0, ((value >> 8) & 0xFF) as f32 / 255.0, (value & 0xFF) as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, s.clamp(0.0, 1.0), l)
}

/// Hue (0 to 360), saturation and lightness (0 to 1) as a colour (0xRRGGBB).
fn from_hsl(h: f32, s: f32, l: f32) -> u32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let byte = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(r) << 16) | (byte(g) << 8) | byte(b)
}

/// A colour written as #RRGGBB, RRGGBB or #RGB.
fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.trim().trim_start_matches('#');
    match digits.len() {
        6 => u32::from_str_radix(digits, 16).ok(),
        3 => {
            let v = u32::from_str_radix(digits, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xF, (v >> 4) & 0xF, v & 0xF);
            Some((r * 17) << 16 | (g * 17) << 8 | b * 17)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsl_round_trips() {
        for value in [0xD97757, 0x3B82F6, 0x00D2B4, 0xFFFFFF, 0x000000, 0x808080, 0xF59E0B] {
            let (h, s, l) = to_hsl(value);
            let back = from_hsl(h, s, l);
            for shift in [16, 8, 0] {
                let (a, b) = ((value >> shift) & 0xFF, (back >> shift) & 0xFF);
                assert!(a.abs_diff(b) <= 1, "{value:06X} came back as {back:06X}");
            }
        }
    }

    #[test]
    fn reads_colour_codes() {
        assert_eq!(parse_hex("#D97757"), Some(0xD97757));
        assert_eq!(parse_hex("d97757"), Some(0xD97757));
        assert_eq!(parse_hex("#fa0"), Some(0xFFAA00));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("vert"), None);
    }

    #[test]
    fn profiles_come_after_the_services_with_marks_of_their_own() {
        let mut s = settings::Settings::default();
        s.ai_profiles.push(settings::AiProfile { key: "claude#2".into(), service: "claude".into(), name: "Travail".into(), dir: "C:\\x".into() });
        let all = entries(&s);
        let last = all.last().unwrap();
        assert_eq!(last.name, "Claude Code · Travail");
        assert_eq!(last.profile, Some(0));
        assert!(all[..all.len() - 1].iter().all(|e| e.mark != last.mark));
    }

    #[test]
    fn a_chosen_order_comes_first() {
        let mut s = settings::Settings::default();
        s.ai_order = vec!["cursor".into(), "claude".into()];
        let order = display_order(&s);
        assert_eq!(&order[..3], ["cursor", "claude", "codex"]);
    }
}
