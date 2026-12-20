//! Which applications have an open window: for the dots under the dock's icons, the open
//! applications that are not pinned, and clicks that bring an application to the front.
//!
//! A window counts when Alt+Tab would show it: visible, not cloaked (a window on another
//! virtual desktop or a suspended Store app is cloaked), without an owner, not a tool window,
//! titled, and not one of the shell's own desktop and taskbar windows.
//!
//! A dock item is either the full path of an executable or, for a Store (packaged) application,
//! `shell:AppsFolder\<AUMID>`: its application user model ID, which survives the application's
//! updates while its install folder (which holds the version) does not.
//! Items and windows are matched by keys: an executable's lower-case file name (so a stub such as
//! System32\notepad.exe still matches the Store Notepad.exe that actually owns the window), and
//! `aumid:<lower-case AUMID>` for a packaged application. A window has both keys when it is packaged.

use std::cell::Cell;
use std::collections::HashSet;

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Window classes of the shell itself, which run under explorer.exe without being a File Explorer window.
const SHELL_CLASSES: [&str; 4] = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

/// Processes whose windows Alt+Tab shows but that are not applications to put on the dock:
/// hosts and shell surfaces.
const NOT_APPS: [&str; 7] = [
    "applicationframehost.exe",
    "textinputhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "lockapp.exe",
    "moorlet.exe",
];

/// The prefix of a packaged application's dock item.
pub const APPS_FOLDER: &str = r"shell:AppsFolder\";

/// The AUMID of a packaged application's dock item, `None` for an executable's path.
pub fn aumid_of(item: &str) -> Option<&str> {
    item.get(..APPS_FOLDER.len())
        .filter(|p| p.eq_ignore_ascii_case(APPS_FOLDER))
        .map(|_| &item[APPS_FOLDER.len()..])
}

/// The key a dock item is matched by.
pub fn item_key(item: &str) -> String {
    match aumid_of(item) {
        Some(aumid) => format!("aumid:{}", aumid.to_lowercase()),
        None => exe_name(item),
    }
}

/// A window Alt+Tab would show, and the executable behind it.
struct AppWindow {
    hwnd: HWND,
    /// Lower-case file name.
    exe: String,
    path: String,
    /// The application user model ID, for a packaged application.
    aumid: Option<String>,
}

impl AppWindow {
    fn has_key(&self, key: &str) -> bool {
        self.exe == key || self.aumid_key().is_some_and(|k| k == key)
    }
    fn aumid_key(&self) -> Option<String> {
        self.aumid.as_ref().map(|a| format!("aumid:{}", a.to_lowercase()))
    }
    /// What the dock shows for this window's application: its AUMID item when packaged, else its path.
    fn item(&self) -> String {
        match &self.aumid {
            Some(aumid) => format!("{APPS_FOLDER}{aumid}"),
            None => self.path.clone(),
        }
    }
}

/// Every key of every application with a window Alt+Tab would show.
pub fn open_apps() -> HashSet<String> {
    dock_windows().into_iter().flat_map(|w| std::iter::once(w.exe.clone()).chain(w.aumid_key())).collect()
}

/// Every application with a window Alt+Tab would show, as (its keys, its dock item), front-most
/// first, once each, without hosts and shell surfaces.
pub fn open_app_items() -> Vec<(Vec<String>, String)> {
    let mut seen = HashSet::new();
    dock_windows()
        .into_iter()
        .filter(|w| !NOT_APPS.contains(&w.exe.as_str()) && seen.insert(item_key(&w.item())))
        .map(|w| (std::iter::once(w.exe.clone()).chain(w.aumid_key()).collect(), w.item()))
        .collect()
}

/// Every window Alt+Tab would show, on every screen, front-most first, as (the window, its
/// application's dock item), without hosts and shell surfaces.
pub fn open_windows() -> Vec<(HWND, String)> {
    app_windows().into_iter().filter(|w| !NOT_APPS.contains(&w.exe.as_str())).map(|w| (w.hwnd, w.item())).collect()
}

/// The AUMID of the open packaged application whose executable is `path`, if one is open. Used to
/// replace a dock item saved as a path inside a Store application's versioned install folder.
pub fn aumid_for_path(path: &str) -> Option<String> {
    app_windows().into_iter().find(|w| w.path.eq_ignore_ascii_case(path)).and_then(|w| w.aumid)
}

/// What is in front: the application of `hwnd`, as (its key, its dock item), or `None` for the
/// desktop or a window whose process cannot be read.
pub fn app_of(hwnd: HWND) -> Option<(String, String)> {
    if hwnd.is_invalid() {
        return None;
    }
    let mut class = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    if ["Progman", "WorkerW"].contains(&String::from_utf16_lossy(&class[..len]).as_str()) {
        return None;
    }
    let (path, aumid) = process_identity(hwnd)?;
    let window = AppWindow { hwnd, exe: exe_name(&path), path, aumid };
    if NOT_APPS.contains(&window.exe.as_str()) {
        return None;
    }
    let item = window.item();
    Some((item_key(&item), item))
}

/// The front-most window Alt+Tab would show on `monitor`, unless it is minimized.
pub fn front_window_on(monitor: windows::Win32::Graphics::Gdi::HMONITOR) -> Option<HWND> {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    app_windows()
        .into_iter()
        .filter(|w| !NOT_APPS.contains(&w.exe.as_str()))
        .find(|w| unsafe { MonitorFromWindow(w.hwnd, MONITOR_DEFAULTTONEAREST) } == monitor)
        .map(|w| w.hwnd)
        .filter(|&hwnd| unsafe { !IsIconic(hwnd).as_bool() })
}

/// Minimizes every window Alt+Tab would show, except those of the application with key `keep`.
pub fn minimize_all_but(keep: &str) {
    for w in app_windows() {
        if !w.has_key(keep) && !NOT_APPS.contains(&w.exe.as_str()) {
            unsafe {
                let _ = ShowWindow(w.hwnd, SW_MINIMIZE);
            }
        }
    }
}

/// The windows Alt+Tab would show for the application with key `key`, front-most first.
pub fn windows_of(key: &str) -> Vec<HWND> {
    app_windows().into_iter().filter(|w| w.has_key(key)).map(|w| w.hwnd).collect()
}

/// The windows of the application with key `key` that the dock shows (see `set_dock_screen`),
/// front-most first.
pub fn dock_windows_of(key: &str) -> Vec<HWND> {
    dock_windows().into_iter().filter(|w| w.has_key(key)).map(|w| w.hwnd).collect()
}

thread_local! {
    /// The last window of another process that came to the foreground.
    static LAST_FOREGROUND: Cell<HWND> = Cell::new(HWND::default());
}

/// Follows which window of another process is in front. Needed because during a click on the dock
/// `GetForegroundWindow` can report no window at all, while the click must know whether the
/// application is already in front.
pub fn watch_foreground() {
    unsafe {
        LAST_FOREGROUND.set(GetForegroundWindow());
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
    }
}

unsafe extern "system" fn on_foreground(_hook: HWINEVENTHOOK, _event: u32, hwnd: HWND, _object: i32, _child: i32, _thread: u32, _time: u32) {
    LAST_FOREGROUND.set(hwnd);
}

/// The window the user is in: the foreground window, or, when there is none or it is the dock
/// itself, the last window of another process that was. A minimized window is never in front:
/// after one is minimized, Windows may give the foreground to no other window.
pub fn foreground() -> HWND {
    unsafe {
        let mut window = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if window.is_invalid() || pid == GetCurrentProcessId() {
            window = LAST_FOREGROUND.get();
        }
        if IsIconic(window).as_bool() { HWND::default() } else { window }
    }
}

/// Brings `hwnd` to the front, restoring it first if it is minimized.
pub fn bring_to_front(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        // Allowed: the click that asked for it is this process's last input.
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Every window Alt+Tab would show, with its executable, in Z-order
/// (EnumWindows walks top-level windows from the top down).
fn app_windows() -> Vec<AppWindow> {
    let mut found = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut found as *mut Vec<AppWindow> as isize));
    }
    found
}

/// The screen whose windows alone the dock shows (0: every screen's). Those of other virtual
/// desktops are never shown: Windows cloaks them.
static DOCK_SCREEN: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Shows on the dock only the windows on `screen`, or those of every screen (`None`).
pub fn set_dock_screen(screen: Option<windows::Win32::Graphics::Gdi::HMONITOR>) {
    DOCK_SCREEN.store(screen.map_or(0, |m| m.0 as isize), std::sync::atomic::Ordering::Relaxed);
}

/// The windows the dock shows: every application window, or those on its screen.
fn dock_windows() -> Vec<AppWindow> {
    let screen = DOCK_SCREEN.load(std::sync::atomic::Ordering::Relaxed);
    let mut windows = app_windows();
    if screen != 0 {
        use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
        windows.retain(|w| unsafe { MonitorFromWindow(w.hwnd, MONITOR_DEFAULTTONEAREST) }.0 as isize == screen);
    }
    windows
}

/// The lower-case file name of `path`, as `open_apps` reports it.
pub fn exe_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_lowercase()
}

extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let found = unsafe { &mut *(lparam.0 as *mut Vec<AppWindow>) };
    if is_app_window(hwnd)
        && let Some((path, aumid)) = process_identity(hwnd)
    {
        found.push(AppWindow { hwnd, exe: exe_name(&path), path, aumid });
    }
    BOOL(1)
}

fn is_app_window(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()) {
            return false;
        }
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex_style & WS_EX_TOOLWINDOW.0 != 0 || GetWindowTextLengthW(hwnd) == 0 {
            return false;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4).is_ok() && cloaked != 0 {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        !SHELL_CLASSES.contains(&class.as_str())
    }
}

/// The executable path of the application behind the window, and its AUMID when it is packaged.
///
/// A Store application such as Settings draws into a frame that belongs to ApplicationFrameHost;
/// the application itself owns the frame's `Windows.UI.Core.CoreWindow` child, which names it.
fn process_identity(hwnd: HWND) -> Option<(String, Option<String>)> {
    let own = window_process(hwnd)?;
    if exe_name(&own.0) != "applicationframehost.exe" {
        return Some(own);
    }
    let core = unsafe { FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), PCWSTR::null()) }.ok();
    Some(core.and_then(window_process).unwrap_or(own))
}

/// The executable path of the window's own process, and its AUMID when the process is packaged.
fn window_process(hwnd: HWND) -> Option<(String, Option<String>)> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut size).is_ok();
        let path = ok.then(|| String::from_utf16_lossy(&buffer[..size as usize]));
        let aumid = path.as_ref().and_then(|_| process_aumid(process));
        let _ = CloseHandle(process);
        path.map(|p| (p, aumid))
    }
}

/// The process's application user model ID; `None` for a process that is not packaged.
fn process_aumid(process: HANDLE) -> Option<String> {
    unsafe {
        let mut buffer = [0u16; 512];
        let mut len = buffer.len() as u32;
        if GetApplicationUserModelId(process, &mut len, Some(PWSTR(buffer.as_mut_ptr()))) != ERROR_SUCCESS {
            return None;
        }
        // `len` counts the terminating null.
        let id = String::from_utf16_lossy(&buffer[..len.saturating_sub(1) as usize]);
        (!id.is_empty()).then_some(id)
    }
}
