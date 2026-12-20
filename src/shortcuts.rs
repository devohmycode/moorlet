//! Keyboard shortcuts: a key combination for any action of Moorlet's menus, active in every
//! application (`RegisterHotKey`). The actions are grouped as the menus are; the user picks a
//! combination by pressing it in the « Raccourcis clavier » page of the logo menu.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// An action a shortcut can run: its key in the settings, a Fluent icon and its name.
pub struct Action {
    pub key: String,
    pub glyph: char,
    pub name: String,
}

/// The actions of one menu.
pub struct Group {
    pub name: &'static str,
    pub glyph: char,
    pub actions: Vec<Action>,
}

fn action(key: &str, glyph: char, name: &str) -> Action {
    Action { key: key.to_string(), glyph, name: name.to_string() }
}

/// Every action a shortcut can run, by menu.
pub fn groups() -> Vec<Group> {
    let mut layout = vec![action("window.maximize", '\u{E740}', "Plein écran")];
    layout.extend(crate::layout::ZONES.iter().enumerate().map(|(i, (_, name, glyph))| action(&format!("window.zone.{i}"), *glyph, name)));
    vec![
        Group {
            name: "Menu Moorlet",
            glyph: '\u{E80F}',
            actions: vec![
                action("logo.about", '\u{E946}', "À propos de ce PC"),
                action("logo.all_apps", '\u{E71D}', "Toutes les applications"),
                action("logo.desktop", '\u{E7F4}', "Afficher le bureau"),
                action("logo.settings", '\u{E713}', "Paramètres Windows"),
                action("logo.tasks", '\u{E9D9}', "Gestionnaire des tâches"),
                action("logo.sleep", '\u{E708}', "Mettre en veille"),
                action("logo.restart", '\u{E777}', "Redémarrer…"),
                action("logo.shut_down", '\u{E7E8}', "Arrêter…"),
                action("logo.lock", '\u{E72E}', "Verrouiller l'écran"),
                action("logo.sign_out", '\u{E748}', "Se déconnecter…"),
                action("logo.quit", '\u{E711}', "Quitter Moorlet"),
            ],
        },
        Group {
            name: "Réglages de Moorlet",
            glyph: '\u{E771}',
            actions: vec![
                action("options.full_width", '\u{E740}', "Barre sur toute la largeur"),
                action("options.bar_autohide", '\u{E8A0}', "Masquer automatiquement la barre"),
                action("options.bar_autofold", '\u{E73F}', "Réduire automatiquement la barre"),
                action("options.reset_order", '\u{E72C}', "Réinitialiser l'ordre de la barre"),
                action("options.dock_screen", '\u{E7F4}', "Dock : fenêtres de son écran"),
                action("options.dock_badges", '\u{EA8F}', "Dock : nombre de notifications"),
                action("options.hide_taskbar", '\u{E75B}', "Remplacer la barre des tâches"),
                action("options.autostart", '\u{E7E8}', "Ouvrir à l'ouverture de session"),
            ],
        },
        Group {
            name: "Panneaux de la barre",
            glyph: '\u{E8A9}',
            actions: vec![
                action("launcher.show", '\u{E721}', "Lanceur d'applications"),
        action("clipboard.show", '\u{E77F}', "Historique du presse-papiers"),
                action("panel.logo", '\u{E80F}', "Menu Moorlet"),
                action("panel.app", '\u{E737}', "Application au premier plan"),
                action("panel.notifications", '\u{EA8F}', "Notifications"),
                action("panel.media", '\u{EC4F}', "Lecture en cours"),
                action("panel.ai", '\u{E99A}', "Usage des IA"),
                action("panel.weather", '\u{E753}', "Météo"),
                action("panel.clock", '\u{E823}', "Date et heure"),
                action("panel.network", '\u{E701}', "Réseau"),
                action("panel.hardware", '\u{E9D9}', "Ressources système"),
                action("panel.sound", '\u{E767}', "Son"),
                action("panel.battery", '\u{E83F}', "Batterie"),
                action("panel.display", '\u{E7F4}', "Écran"),
                action("panel.devices", '\u{E772}', "Appareils"),
            ],
        },
        Group { name: "Disposer la fenêtre", glyph: '\u{E737}', actions: layout },
        Group {
            name: "Fenêtre au premier plan",
            glyph: '\u{E8A7}',
            actions: vec![
                action("window.minimize", '\u{E921}', "Réduire la fenêtre"),
                action("window.minimize_others", '\u{E7C4}', "Réduire les autres apps"),
                action("window.quit", '\u{E711}', "Quitter l'application"),
            ],
        },
        Group {
            name: "Notifications",
            glyph: '\u{EA8F}',
            actions: vec![
                action("notifications.quiet", '\u{E708}', "Ne pas déranger"),
                action("notifications.clear", '\u{E74D}', "Tout effacer"),
                action("notifications.centre", '\u{E91C}', "Ouvrir les notifications Windows"),
            ],
        },
        Group {
            name: "Son",
            glyph: '\u{E767}',
            actions: vec![
                action("sound.mute", '\u{E74F}', "Couper ou rétablir le son"),
                action("sound.up", '\u{E995}', "Monter le volume"),
                action("sound.down", '\u{E993}', "Baisser le volume"),
                action("sound.mic_mute", '\u{F781}', "Couper ou rétablir le micro"),
            ],
        },
        Group {
            name: "Lecture en cours",
            glyph: '\u{EC4F}',
            actions: vec![
                action("media.play_pause", '\u{E768}', "Lecture ou pause"),
                action("media.next", '\u{E893}', "Suivant"),
                action("media.previous", '\u{E892}', "Précédent"),
            ],
        },
    ]
}

/// A key's name as printed on French keyboards.
pub fn key_name(vk: u32) -> String {
    let key = VIRTUAL_KEY(vk as u16);
    let named = match key {
        VK_SPACE => "Espace",
        VK_RETURN => "Entrée",
        VK_TAB => "Tab",
        VK_BACK => "Retour arrière",
        VK_DELETE => "Suppr",
        VK_INSERT => "Inser",
        VK_HOME => "Début",
        VK_END => "Fin",
        VK_PRIOR => "Page préc.",
        VK_NEXT => "Page suiv.",
        VK_ESCAPE => "Échap",
        VK_LEFT => "←",
        VK_UP => "↑",
        VK_RIGHT => "→",
        VK_DOWN => "↓",
        VK_SNAPSHOT => "Impr. écran",
        VK_PAUSE => "Pause",
        VK_APPS => "Menu",
        VK_VOLUME_MUTE => "Muet",
        VK_VOLUME_UP => "Volume +",
        VK_VOLUME_DOWN => "Volume −",
        VK_MEDIA_PLAY_PAUSE => "Lecture",
        VK_MEDIA_NEXT_TRACK => "Piste suivante",
        VK_MEDIA_PREV_TRACK => "Piste précédente",
        VK_MULTIPLY => "Pavé *",
        VK_ADD => "Pavé +",
        VK_SUBTRACT => "Pavé −",
        VK_DIVIDE => "Pavé /",
        VK_DECIMAL => "Pavé .",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    match vk {
        0x30..=0x39 | 0x41..=0x5A => return char::from(vk as u8).to_string(),
        0x60..=0x69 => return format!("Pavé {}", vk - 0x60),
        0x70..=0x87 => return format!("F{}", vk - 0x6F),
        _ => {}
    }
    // Other keys (punctuation): the name the keyboard's layout gives.
    let mut text = [0u16; 32];
    let scan = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) };
    let len = unsafe { GetKeyNameTextW((scan << 16) as i32, &mut text) };
    if len > 0 { String::from_utf16_lossy(&text[..len as usize]) } else { format!("Touche {vk}") }
}

/// A combination as shown: « Ctrl + Maj + P ».
pub fn combo_text((mods, vk): (u32, u32)) -> String {
    let mut parts = Vec::new();
    for (flag, name) in [(MOD_CONTROL, "Ctrl"), (MOD_SHIFT, "Maj"), (MOD_ALT, "Alt"), (MOD_WIN, "Win")] {
        if mods & flag.0 != 0 {
            parts.push(name.to_string());
        }
    }
    parts.push(key_name(vk));
    parts.join(" + ")
}

/// The first hot key's id; the others follow, in the order of `ACTIVE`.
const FIRST_ID: i32 = 0x5100;

thread_local! {
    /// The window the hot keys are sent to, and the action of each, by id from `FIRST_ID`.
    static HOST: Cell<HWND> = Cell::new(HWND::default());
    static ACTIVE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The actions whose combination Windows refused (another application, or Windows, holds it).
    static FAILED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// Makes every shortcut of `shortcuts` work in any application, sent to `host` as `WM_HOTKEY`;
/// those set before are taken back first.
pub fn register(host: HWND, shortcuts: &BTreeMap<String, (u32, u32)>) {
    suspend();
    HOST.set(host);
    let mut failed = HashSet::new();
    let mut active = Vec::new();
    for (key, &(mods, vk)) in shortcuts {
        if vk == 0 {
            continue;
        }
        let id = FIRST_ID + active.len() as i32;
        let ok = unsafe { RegisterHotKey(Some(host), id, HOT_KEY_MODIFIERS(mods | MOD_NOREPEAT.0), vk) }.is_ok();
        if !ok {
            failed.insert(key.clone());
        }
        active.push(key.clone());
    }
    ACTIVE.with(|a| *a.borrow_mut() = active);
    FAILED.with(|f| *f.borrow_mut() = failed);
}

/// Takes every shortcut back from Windows (while the user presses a new one, it must reach the
/// panel); `register` gives them again.
pub fn suspend() {
    let host = HOST.get();
    let count = ACTIVE.with(|a| std::mem::take(&mut *a.borrow_mut()).len());
    for i in 0..count {
        unsafe {
            let _ = UnregisterHotKey(Some(host), FIRST_ID + i as i32);
        }
    }
}

/// The action of hot key `id`, when it is one of the shortcuts.
pub fn action_of(id: i32) -> Option<String> {
    let index = usize::try_from(id - FIRST_ID).ok()?;
    ACTIVE.with(|a| a.borrow().get(index).cloned())
}

/// Whether Windows refused the shortcut of action `key`.
pub fn refused(key: &str) -> bool {
    FAILED.with(|f| f.borrow().contains(key))
}

/// Gives `action` the combination `combo` (none when its key is 0), taking it from any other
/// action that had it.
pub fn assign(shortcuts: &mut BTreeMap<String, (u32, u32)>, action: &str, combo: (u32, u32)) {
    shortcuts.retain(|k, c| k != action && *c != combo);
    if combo.1 != 0 {
        shortcuts.insert(action.to_string(), combo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_a_combination_in_order() {
        let combo = (MOD_SHIFT.0 | MOD_CONTROL.0, 'P' as u32);
        assert_eq!(combo_text(combo), "Ctrl + Maj + P");
        assert_eq!(combo_text((MOD_ALT.0, VK_F4.0 as u32)), "Alt + F4");
    }

    #[test]
    fn a_combination_moves_from_one_action_to_another() {
        let mut map = BTreeMap::new();
        let combo = (MOD_CONTROL.0, 'K' as u32);
        assign(&mut map, "a", combo);
        assign(&mut map, "b", combo);
        assert_eq!(map.get("a"), None);
        assert_eq!(map.get("b"), Some(&combo));
        assign(&mut map, "b", (0, 0));
        assert!(map.is_empty());
    }

    #[test]
    fn action_keys_are_unique() {
        let mut seen = HashSet::new();
        for group in groups() {
            for a in group.actions {
                assert!(seen.insert(a.key.clone()), "{} twice", a.key);
            }
        }
    }
}
