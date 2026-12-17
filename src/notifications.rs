//! How many notifications wait unread, for a badge on the bar's bell.
//!
//! An application that is not packaged cannot read Windows' notifications themselves. The
//! taskbar's own notifications button says how many are new in its accessible name, such as
//! "Notifications 2 nouvelles notifications": a background thread reads that name through UI
//! Automation every `EVERY` and keeps the first number in it (0 when there is none).

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, IUIAutomationTogglePattern, TreeScope_Children, TreeScope_Descendants,
    UIA_AutomationIdPropertyId, UIA_ClassNamePropertyId, UIA_InvokePatternId, UIA_TogglePatternId,
};

const EVERY: Duration = Duration::from_secs(3);

static UNREAD: AtomicU32 = AtomicU32::new(0);

/// Starts the background reader (call once).
pub fn start() {
    std::thread::spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let automation: Option<IUIAutomation> = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };
        let Some(automation) = automation else { return };
        loop {
            if let Some(count) = read_unread(&automation) {
                UNREAD.store(count, Ordering::Relaxed);
            }
            let counts = count_by_app(&recent(BADGE_LIMIT));
            if let Ok(mut by_app) = BY_APP.lock() {
                *by_app = counts;
            }
            std::thread::sleep(EVERY);
        }
    });
}

/// The number of unread notifications, as last read.
pub fn unread() -> u32 {
    UNREAD.load(Ordering::Relaxed)
}

/// At most this many of the centre's notifications are counted for the dock's badges.
const BADGE_LIMIT: usize = 200;

/// How many notifications the centre keeps for each application, by its id in lower case, as last read.
static BY_APP: std::sync::Mutex<Vec<(String, u32)>> = std::sync::Mutex::new(Vec::new());

fn count_by_app(toasts: &[Toast]) -> Vec<(String, u32)> {
    let mut counts: Vec<(String, u32)> = Vec::new();
    for toast in toasts {
        let app = toast.app.to_lowercase();
        match counts.iter_mut().find(|c| c.0 == app) {
            Some(c) => c.1 += 1,
            None => counts.push((app, 1)),
        }
    }
    counts
}

/// How many notifications the centre keeps for the dock item matched by `key` (see
/// `running::item_key`): a packaged application's `aumid:<id>`, or an executable's file name.
pub fn pending_for(key: &str) -> u32 {
    let Ok(by_app) = BY_APP.lock() else { return 0 };
    by_app.iter().filter(|(app, _)| sender_is(app, key)).map(|c| c.1).sum()
}

/// Whether notifications sent as `app` (lower case) come from the dock item matched by `key`.
///
/// A packaged application sends under its own id. A desktop application chooses one: often its
/// executable's path (`{folder id}\…\app.exe`), its file name inside a longer id
/// (`Microsoft.Office.OUTLOOK.EXE.15`), or its name as the last part of one (`Chrome`,
/// `com.squirrel.Discord.Discord`, `MSEdge`).
fn sender_is(app: &str, key: &str) -> bool {
    if let Some(aumid) = key.strip_prefix("aumid:") {
        return app == aumid;
    }
    let exe = key;
    let Some(stem) = exe.strip_suffix(".exe").filter(|s| !s.is_empty()) else { return false };
    app.contains(exe) || app.rsplit(['\\', '.', '!']).next() == Some(stem)
}

fn read_unread(automation: &IUIAutomation) -> Option<u32> {
    unsafe {
        let root = automation.GetRootElement().ok()?;
        let taskbar = automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from("Shell_TrayWnd")).ok()?;
        let taskbar = root.FindFirst(TreeScope_Children, &taskbar).ok()?;
        let button = automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from("SystemTray.OmniButtonRight")).ok()?;
        let name = taskbar.FindFirst(TreeScope_Descendants, &button).ok()?.CurrentName().ok()?.to_string();
        // The first number in the name; a name without one means none are new.
        let digits: String = name.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
        Some(digits.parse().unwrap_or(0))
    }
}

/// A notification Windows keeps in its notification centre.
pub struct Toast {
    /// The application's AppUserModelID, such as "Microsoft.Windows.Explorer".
    pub app: String,
    pub title: String,
    pub body: String,
    /// When it arrived, Unix milliseconds.
    pub at: u64,
}

/// The notifications Windows keeps, newest first (at most `limit`).
///
/// An application that is not packaged cannot use Windows' notification listener; Windows keeps
/// the notification centre's content in `%LOCALAPPDATA%\Microsoft\Windows\Notifications\
/// wpndatabase.db`, which is read here, read-only, as the centre shows it.
pub fn recent(limit: usize) -> Vec<Toast> {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return Vec::new() };
    let database = std::path::PathBuf::from(local).join("Microsoft").join("Windows").join("Notifications").join("wpndatabase.db");
    let sql = "SELECT h.PrimaryId, n.ArrivalTime, n.Payload FROM Notification n JOIN NotificationHandler h ON h.RecordId = n.HandlerId \
               WHERE n.Type = 'toast' ORDER BY n.ArrivalTime DESC";
    // More than asked for: some are left out below.
    let Ok(rows) = crate::sqlite::query_rows(&database, sql, 3, limit * 4) else { return Vec::new() };
    let mut seen = std::collections::HashMap::new();
    rows.into_iter()
        .filter(|row| *seen.entry(row[0].clone()).or_insert_with(|| in_centre(&row[0])))
        .filter_map(|row| {
            let texts = toast_texts(&row[2]);
            let title = texts.first()?.clone();
            // FILETIME: 100 ns since 1601.
            let at = row[1].parse::<u64>().ok()?.checked_sub(116_444_736_000_000_000)? / 10_000;
            Some(Toast { app: row[0].clone(), title, body: texts[1..].join(" "), at })
        })
        .filter(|t| !hidden(t))
        .take(limit)
        .collect()
}

/// Whether the notification centre shows `app`'s notifications. Windows keeps those of every
/// sender, but shows only those of an application it knows: one with its own key in the
/// notification settings, where notifications are neither turned off (`Enabled`) nor kept out
/// of the centre (`ShowInActionCenter`).
fn in_centre(app: &str) -> bool {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_DWORD, RegCloseKey, RegGetValueW, RegOpenKeyExW};
    let key = windows::core::HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\{app}"));
    unsafe {
        let mut handle = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &key, None, KEY_READ, &mut handle) != ERROR_SUCCESS {
            return false;
        }
        let _ = RegCloseKey(handle);
        let off = |value: windows::core::PCWSTR| {
            let (mut data, mut bytes) = (1u32, 4u32);
            RegGetValueW(HKEY_CURRENT_USER, &key, value, RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut bytes)) == ERROR_SUCCESS && data == 0
        };
        !off(windows::core::w!("Enabled")) && !off(windows::core::w!("ShowInActionCenter"))
    }
}

/// The texts of a toast's XML, in order: its title, then its lines.
fn toast_texts(xml: &str) -> Vec<String> {
    let mut texts = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<text") {
        let Some(open_end) = rest[start..].find('>') else { break };
        let after = &rest[start + open_end + 1..];
        // A self-closing <text/> holds nothing.
        if rest[start..start + open_end].ends_with('/') {
            rest = after;
            continue;
        }
        let Some(close) = after.find("</text>") else { break };
        let text = unescape(after[..close].trim());
        if !text.is_empty() {
            texts.push(text);
        }
        rest = &after[close..];
    }
    texts
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_sender_to_its_dock_item() {
        assert!(sender_is("microsoft.windowsterminal_8wekyb3d8bbwe!app", "aumid:microsoft.windowsterminal_8wekyb3d8bbwe!app"));
        assert!(sender_is("microsoft.office.outlook.exe.15", "outlook.exe"));
        assert!(sender_is("chrome", "chrome.exe"));
        assert!(sender_is("com.squirrel.discord.discord", "discord.exe"));
        assert!(sender_is(r"{6d809377-6af0-444b-8957-a3773f02200e}\app\tool.exe", "tool.exe"));
        assert!(!sender_is("chrome", "chromium.exe"));
        assert!(!sender_is("microsoft.windows.explorer", "aumid:microsoft.windows.explorer2"));
        assert!(!sender_is("anything", ".exe"));
    }

    #[test]
    fn reads_a_toast_s_texts() {
        let xml = r#"<toast><visual><binding template="ToastGeneric"><text hint-maxLines="1">Titre &amp; co</text><text>Ligne un</text><text/><text>Ligne deux</text></binding></visual></toast>"#;
        assert_eq!(toast_texts(xml), ["Titre & co", "Ligne un", "Ligne deux"]);
    }

    /// Reads the notification centre: prints only how many and of which applications.
    #[test]
    #[ignore]
    fn live() {
        let found = recent(50);
        println!("{} notifications", found.len());
        for t in &found {
            println!("{} · {} caractères", t.app, t.title.len() + t.body.len());
        }
    }
}

/// What to do in Windows' notification centre: clear notifications, or turn Do Not Disturb on or off.
pub enum Clear {
    /// Do Not Disturb, turned on (`true`) or off.
    Quiet(bool),
    All,
    /// An application's notifications, by the name the centre shows (the same as the panel's).
    App(String),
    /// One notification, by its title.
    One { title: String },
}

/// Notifications cleared but maybe still in Windows' store: `recent` leaves them out.
struct Hidden {
    /// Their application (any when `None`).
    app: Option<String>,
    /// Their title (any when `None`).
    title: Option<String>,
    /// When they were cleared, Unix milliseconds: later ones stay shown.
    at: u64,
    since: std::time::Instant,
}

/// How long a cleared notification stays left out: Windows has caught up by then, or failed to.
const HIDDEN_FOR: Duration = Duration::from_secs(60);

static HIDDEN: std::sync::Mutex<Vec<Hidden>> = std::sync::Mutex::new(Vec::new());
/// The clearings `flush` has yet to do.
static PENDING: std::sync::Mutex<Vec<Clear>> = std::sync::Mutex::new(Vec::new());

/// Clears notifications: at once from what `recent` returns, and from Windows' centre at the
/// next `flush`. `app` is the application's id (`All` needs none).
pub fn dismiss(what: Clear, app: Option<String>) {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let title = match &what {
        Clear::One { title } => Some(title.clone()),
        _ => None,
    };
    let app = if matches!(what, Clear::All) { None } else { app };
    if let Ok(mut hidden) = HIDDEN.lock() {
        hidden.push(Hidden { app, title, at, since: std::time::Instant::now() });
    }
    if let Ok(mut pending) = PENDING.lock() {
        pending.push(what);
    }
}

/// Turns Do Not Disturb on or off: at once for `quiet`, in Windows at the next `flush`.
pub fn set_quiet(on: bool) {
    if let Ok(mut wanted) = WANTED.lock() {
        *wanted = Some((on, std::time::Instant::now()));
    }
    if let Ok(mut pending) = PENDING.lock() {
        pending.retain(|p| !matches!(p, Clear::Quiet(_)));
        pending.push(Clear::Quiet(on));
    }
}

/// Do Not Disturb as last asked for, until Windows has caught up or `WANTED_FOR` has passed.
static WANTED: std::sync::Mutex<Option<(bool, std::time::Instant)>> = std::sync::Mutex::new(None);
const WANTED_FOR: Duration = Duration::from_secs(15);

/// Whether Do Not Disturb is on, as last asked for or as Windows says.
pub fn quiet() -> bool {
    let windows = windows_quiet();
    if let Ok(mut wanted) = WANTED.lock()
        && let Some((on, since)) = *wanted
    {
        if windows == Some(on) || since.elapsed() > WANTED_FOR {
            *wanted = None;
        } else {
            return on;
        }
    }
    windows.unwrap_or(false)
}

/// Do Not Disturb as Windows publishes it to every program: the state
/// `WNF_SHEL_QUIETHOURS_ACTIVE_PROFILE_CHANGED`, the profile in use (0: none, so off; 1: priority
/// only; 2: alarms only). Read only; `None` when it cannot be read.
fn windows_quiet() -> Option<bool> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryWnfStateData(
            state: *const u64,
            type_id: *const std::ffi::c_void,
            scope: *const std::ffi::c_void,
            stamp: *mut u32,
            buffer: *mut std::ffi::c_void,
            size: *mut u32,
        ) -> i32;
    }
    const QUIET_HOURS_PROFILE: u64 = 0x0D83_063E_A3BF_1C75;
    let (mut stamp, mut profile, mut size) = (0u32, 0u32, 4u32);
    let status = unsafe { NtQueryWnfStateData(&QUIET_HOURS_PROFILE, std::ptr::null(), std::ptr::null(), &mut stamp, &mut profile as *mut u32 as *mut _, &mut size) };
    (status >= 0).then_some(size == 4 && profile != 0)
}

/// Whether `toast` was cleared and must stay out of sight.
fn hidden(toast: &Toast) -> bool {
    let Ok(mut hidden) = HIDDEN.lock() else { return false };
    hidden.retain(|h| h.since.elapsed() < HIDDEN_FOR);
    hidden.iter().any(|h| {
        toast.at <= h.at && h.app.as_ref().is_none_or(|a| *a == toast.app) && h.title.as_ref().is_none_or(|t| *t == toast.title)
    })
}

/// Does in Windows' notification centre the clearings `dismiss` recorded, on a thread of its own.
///
/// No application can remove another's notifications through Windows' API, and the centre's
/// store is Windows' own: Moorlet opens the centre, presses its own buttons through UI Automation
/// ("Effacer tout", "Effacer toutes les notifications pour …", "Effacer cette notification"), as
/// the user would, and closes it again; meanwhile the centre is kept unseen (`Veil`). The centre
/// takes the front, which would close a panel: it waits until none is open.
pub fn flush() {
    let whats = PENDING.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default();
    if whats.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        while crate::panel::is_open() {
            std::thread::sleep(Duration::from_millis(200));
        }
        let Some(automation) = (unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() }) else { return };
        let opened = centre(&automation).is_none();
        // The window in front, to hand the front back to: the centre closes when it loses it.
        let before = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        // Opened by Moorlet, the centre shows at 1/255 of its opacity: unseen, yet drawn, so its
        // buttons are there (fully transparent, Windows leaves it empty). Put back as it was after.
        let _veil = if opened { Veil::over_centre() } else { None };
        if opened {
            crate::launch("ms-actioncenter:");
        }
        // The centre takes a moment to show.
        let mut found = None;
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(100));
            found = centre(&automation);
            if found.is_some() {
                break;
            }
        }
        let Some(window) = found else { return };
        for what in &whats {
            let _ = press(&automation, &window, what);
            std::thread::sleep(Duration::from_millis(400));
        }
        // Closed again if Moorlet opened it.
        if opened {
            close_centre(&automation, before);
        }
    });
}

/// The notification centre's window made almost transparent while Moorlet uses it; its style is
/// put back when dropped.
struct Veil {
    window: windows::Win32::Foundation::HWND,
    style: isize,
}

/// The centre's window title, in the languages Windows names it.
const CENTRE_TITLES: [windows::core::PCWSTR; 3] =
    [windows::core::w!("Centre de notifications"), windows::core::w!("Notification Center"), windows::core::w!("Notification centre")];

/// The centre's window: it stays, hidden, between two openings.
fn centre_window() -> Option<windows::Win32::Foundation::HWND> {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    CENTRE_TITLES.iter().find_map(|title| unsafe { FindWindowW(windows::core::w!("Windows.UI.Core.CoreWindow"), *title) }.ok().filter(|w| !w.is_invalid()))
}

impl Veil {
    fn over_centre() -> Option<Veil> {
        use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongPtrW, WS_EX_LAYERED};
        let window = centre_window()?;
        unsafe {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            SetWindowLongPtrW(window, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as isize);
            let _ = SetLayeredWindowAttributes(window, windows::Win32::Foundation::COLORREF(0), 1, LWA_ALPHA);
            Some(Veil { window, style })
        }
    }
}

impl Drop for Veil {
    fn drop(&mut self) {
        use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, SetWindowLongPtrW};
        // Once closed: the style put back while it shows would flash it.
        std::thread::sleep(Duration::from_millis(250));
        unsafe { SetWindowLongPtrW(self.window, GWL_EXSTYLE, self.style) };
    }
}

/// Puts the centre's window back as Windows made it, should Moorlet have stopped while it was
/// veiled (Windows never makes it layered itself). Called at start.
pub fn unveil_centre() {
    use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_LAYERED};
    if let Some(window) = centre_window() {
        unsafe {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            if style & WS_EX_LAYERED.0 as isize != 0 {
                SetWindowLongPtrW(window, GWL_EXSTYLE, style & !(WS_EX_LAYERED.0 as isize));
            }
        }
    }
}

/// Closes the centre Moorlet opened: the window that was in front gets the front back, which
/// closes the centre as any click elsewhere would; if it still shows, Escape, which only the
/// centre receives, since it has the keyboard.
fn close_centre(automation: &IUIAutomation, before: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE};
    unsafe {
        if !before.is_invalid() {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(before);
        }
    }
    std::thread::sleep(Duration::from_millis(300));
    if centre(automation).is_none() {
        return;
    }
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_ESCAPE, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    unsafe { SendInput(&[key(false), key(true)], size_of::<INPUT>() as i32) };
}

/// The notification centre's window, when it shows.
fn centre(automation: &IUIAutomation) -> Option<IUIAutomationElement> {
    unsafe {
        let root = automation.GetRootElement().ok()?;
        let grid = automation.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from("NotificationCenterGrid")).ok()?;
        let windows = root.FindAll(TreeScope_Children, &automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from("Windows.UI.Core.CoreWindow")).ok()?).ok()?;
        (0..windows.Length().ok()?).filter_map(|i| windows.GetElement(i).ok()).find(|w| w.FindFirst(TreeScope_Descendants, &grid).is_ok_and(|g| g.CurrentAutomationId().is_ok()))
    }
}

fn invoke(element: &IUIAutomationElement) -> Option<()> {
    unsafe { element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).ok()?.Invoke().ok() }
}

/// The centre's buttons with AutomationId `id`, under `scope`.
fn buttons(automation: &IUIAutomation, scope: &IUIAutomationElement, id: &str) -> Vec<IUIAutomationElement> {
    unsafe {
        let Ok(condition) = automation.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(id)) else { return Vec::new() };
        let Ok(all) = scope.FindAll(TreeScope_Descendants, &condition) else { return Vec::new() };
        (0..all.Length().unwrap_or(0)).filter_map(|i| all.GetElement(i).ok()).collect()
    }
}

/// The centre's Do Not Disturb switch, at the top of its notifications: the element whose class or
/// id names it (`NC_DoNotDisturb`), else whose name does, and that can be pressed.
fn quiet_switch(automation: &IUIAutomation, window: &IUIAutomationElement) -> Option<IUIAutomationElement> {
    unsafe {
        let all = window.FindAll(TreeScope_Descendants, &automation.CreateTrueCondition().ok()?).ok()?;
        let pressable = |e: &IUIAutomationElement| {
            e.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId).is_ok() || e.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).is_ok()
        };
        let elements: Vec<IUIAutomationElement> = (0..all.Length().ok()?).filter_map(|i| all.GetElement(i).ok()).collect();
        let by_id = |e: &IUIAutomationElement| {
            let class = e.CurrentClassName().map(|c| c.to_string()).unwrap_or_default();
            let id = e.CurrentAutomationId().map(|c| c.to_string()).unwrap_or_default();
            format!("{class} {id}").to_lowercase().contains("donotdisturb")
        };
        let by_name = |e: &IUIAutomationElement| {
            // Its name starts so; a notification that only mentions it is not pressed.
            let name = name(e).to_lowercase();
            let class = e.CurrentClassName().map(|c| c.to_string()).unwrap_or_default();
            class != "ListViewItem" && (name.starts_with("ne pas déranger") || name.starts_with("do not disturb"))
        };
        elements.iter().find(|e| by_id(e) && pressable(e)).or_else(|| elements.iter().find(|e| by_name(e) && pressable(e))).cloned()
    }
}

fn name(element: &IUIAutomationElement) -> String {
    unsafe { element.CurrentName() }.map(|n| n.to_string()).unwrap_or_default()
}

fn press(automation: &IUIAutomation, window: &IUIAutomationElement, what: &Clear) -> Option<()> {
    match what {
        Clear::All => invoke(buttons(automation, window, "ClearAllButton").first()?),
        Clear::Quiet(on) => {
            if windows_quiet() == Some(*on) {
                return Some(());
            }
            let switch = quiet_switch(automation, window)?;
            unsafe {
                match switch.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) {
                    Ok(toggle) => toggle.Toggle().ok(),
                    Err(_) => invoke(&switch),
                }
            }
        }
        // A group's button names its application: "Effacer toutes les notifications pour Claude".
        Clear::App(app) => {
            let suffix = format!(" {app}");
            invoke(buttons(automation, window, "DismissButton").iter().find(|b| name(b).ends_with(&suffix))?)
        }
        Clear::One { title, .. } => {
            // Older notifications of a group are folded away: unfold them first.
            for more in buttons(automation, window, "SeeMoreLessButton") {
                if name(&more).starts_with('+') {
                    let _ = invoke(&more);
                }
            }
            std::thread::sleep(Duration::from_millis(250));
            let items = unsafe {
                let condition = automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from("ListViewItem")).ok()?;
                window.FindAll(TreeScope_Descendants, &condition).ok()?
            };
            let item = (0..unsafe { items.Length() }.ok()?).filter_map(|i| unsafe { items.GetElement(i) }.ok()).find(|item| name(item).contains(title.as_str()))?;
            invoke(buttons(automation, &item, "DismissButton").first()?)
        }
    }
}
