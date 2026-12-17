//! The applications that sit in the taskbar's notification area, for the menu bar.
//!
//! Windows 11 does not let other programs read the notification area's icons, which live hidden
//! behind the taskbar's "show hidden icons" arrow. It does keep, for every application that ever
//! put an icon there, its executable and tooltip under
//! `HKCU\Control Panel\NotifyIconSettings`, with a picture of the icon itself (`IconSnapshot`, a
//! PNG), and how the application names the icon: a GUID (`IconGuid`), or a number (`UID`) for one
//! of its windows. The registry remembers icons long gone, so the bar shows only those the taskbar
//! still has: `Shell_NotifyIconGetRect` answers for an icon that exists, by its GUID, or by its
//! number tried on each window of the application's running processes. Each icon shows with its
//! picture (or, without one, the executable's own icon).

use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, MAX_PATH};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, NOTIFYICONIDENTIFIER, SHGetKnownFolderPath, Shell_NotifyIconGetRect};
use windows::core::*;

/// At most this many applications (those without room on the bar go under its chevron).
const MOST: usize = 32;

/// An application with a notification-area icon.
#[derive(Clone, PartialEq, Debug)]
pub struct TrayApp {
    pub path: String,
    /// The tooltip it gave its icon, or its file name.
    pub name: String,
    /// The icon as Windows last showed it, a PNG: the right picture even for an icon put there by
    /// another program on the application's behalf (a Windhawk mod's icon belongs to explorer.exe).
    pub snapshot: Option<Vec<u8>>,
    /// How the application names its icon: a GUID, or a number for one of its windows.
    guid: Option<GUID>,
    uid: Option<u32>,
    /// The icon came with no tooltip: `name` is the file's name until the application's own
    /// name replaces it.
    untitled: bool,
}

/// The applications with a notification-area icon whose executable runs now, in the order
/// Windows keeps them, without `skip` (lower-case executable paths, such as Moorlet's own).
pub fn running_tray_apps(skip: &HashSet<String>) -> Vec<TrayApp> {
    let running = running_processes();
    let windows = windows_by_process();
    let mut seen = HashSet::new();
    known_tray_apps()
        .into_iter()
        .filter(|a| {
            let key = a.path.to_lowercase();
            // Each application once; the icons explorer.exe holds for others (Windhawk mods) each
            // once by their name.
            let explorer = key.ends_with("\\explorer.exe");
            // An explorer.exe icon without a tooltip is one of Windows' own (safely remove
            // hardware…), which a click here could not reach.
            if explorer && a.untitled {
                return false;
            }
            // An icon named by a GUID is known by the taskbar's answer alone, even when its program
            // runs where this user cannot read it (NVIDIA's container); one named by a number
            // needs the windows of its program's processes.
            let file = key.rsplit('\\').next().unwrap_or(&key);
            // Its processes: those read by their path, and those known by their file name alone.
            let pids: Vec<u32> = running.get(&key).into_iter().chain(running.get(&format!("?{file}"))).flatten().copied().collect();
            if skip.contains(&key) || (a.guid.is_none() && pids.is_empty()) || !shown(a, &pids, &windows) {
                return false;
            }
            let one = if explorer { format!("{key}|{}", a.name) } else { key.clone() };
            seen.insert(one)
        })
        .take(MOST)
        .map(|mut a| {
            // Without a tooltip: the name the application gives itself, as the dock shows it,
            // rather than its file's ("Raycast", not "Raycast.exe").
            if a.untitled {
                a.name = own_name(&a.path);
            }
            a
        })
        .collect()
}

/// An application's own name (its file description, or its package's name), read once.
fn own_name(path: &str) -> String {
    static NAMES: std::sync::OnceLock<std::sync::Mutex<HashMap<String, String>>> = std::sync::OnceLock::new();
    let names = NAMES.get_or_init(Default::default);
    if let Some(name) = names.lock().ok().and_then(|n| n.get(path).cloned()) {
        return name;
    }
    let name = crate::apps::display_name(path);
    if let Ok(mut n) = names.lock() {
        n.insert(path.to_string(), name.clone());
    }
    name
}

/// Every application Windows remembers in the notification area.
fn known_tray_apps() -> Vec<TrayApp> {
    let mut apps = Vec::new();
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, w!("Control Panel\\NotifyIconSettings"), None, KEY_READ, &mut root) != ERROR_SUCCESS {
            return apps;
        }
        for index in 0.. {
            let mut name = [0u16; 64];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(root, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            let subkey = HSTRING::from_wide(&name[..len as usize]);
            let Some(path) = string_value(root, &subkey, w!("ExecutablePath")).map(|p| expand_known_folder(&p)) else { continue };
            let file = path.rsplit('\\').next().unwrap_or(&path).to_string();
            let tooltip = string_value(root, &subkey, w!("InitialTooltip")).filter(|t| !t.trim().is_empty());
            let untitled = tooltip.is_none();
            let name = tooltip.map(|t| t.lines().next().unwrap_or("").trim().to_string()).unwrap_or(file);
            let snapshot = binary_value(root, &subkey, w!("IconSnapshot"));
            let guid = string_value(root, &subkey, w!("IconGuid")).and_then(|g| GUID::try_from(g.trim_matches(['{', '}'])).ok());
            let uid = dword_value(root, &subkey, w!("UID"));
            apps.push(TrayApp { path, name, snapshot, guid, uid, untitled });
        }
        let _ = RegCloseKey(root);
    }
    apps
}

unsafe fn string_value(root: HKEY, subkey: &HSTRING, value: PCWSTR) -> Option<String> {
    unsafe {
        let mut buffer = [0u16; 1024];
        let mut bytes = (buffer.len() * 2) as u32;
        let status = RegGetValueW(root, subkey, value, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr() as *mut _), Some(&mut bytes));
        if status != ERROR_SUCCESS {
            return None;
        }
        let chars = (bytes as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buffer[..chars]))
    }
}

unsafe fn dword_value(root: HKEY, subkey: &HSTRING, value: PCWSTR) -> Option<u32> {
    unsafe {
        let mut data = 0u32;
        let mut bytes = 4u32;
        let status = RegGetValueW(root, subkey, value, RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut bytes));
        (status == ERROR_SUCCESS).then_some(data)
    }
}

/// Whether the taskbar has `app`'s icon now: by its GUID, or by its number on one of the windows
/// of its processes `pids`. An entry that names its icon neither way is taken as shown.
fn shown(app: &TrayApp, pids: &[u32], windows: &HashMap<u32, Vec<HWND>>) -> bool {
    let exists = |hwnd: HWND, uid: u32, guid: GUID| {
        let id = NOTIFYICONIDENTIFIER { cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: hwnd, uID: uid, guidItem: guid };
        unsafe { Shell_NotifyIconGetRect(&id) }.is_ok()
    };
    match (app.guid, app.uid) {
        (Some(guid), _) => exists(HWND::default(), 0, guid),
        (None, Some(uid)) => pids.iter().flat_map(|p| windows.get(p).into_iter().flatten()).any(|&w| exists(w, uid, GUID::zeroed())),
        (None, None) => true,
    }
}

/// Every window, top-level and message-only (which programs use to hear their icon's clicks), by
/// the process that owns it.
fn windows_by_process() -> HashMap<u32, Vec<HWND>> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE};
    let mut by_process: HashMap<u32, Vec<HWND>> = HashMap::new();
    unsafe {
        let mut add = |hwnd: HWND| {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            by_process.entry(pid).or_default().push(hwnd);
        };
        unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
            let add = unsafe { &mut *(data.0 as *mut &mut dyn FnMut(HWND)) };
            add(hwnd);
            true.into()
        }
        let mut callback: &mut dyn FnMut(HWND) = &mut add;
        let _ = EnumWindows(Some(each), LPARAM(&mut callback as *mut _ as isize));
        let mut after: Option<HWND> = None;
        while let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), after, PCWSTR::null(), PCWSTR::null()) {
            if hwnd.is_invalid() {
                break;
            }
            callback(hwnd);
            after = Some(hwnd);
        }
    }
    by_process
}

unsafe fn binary_value(root: HKEY, subkey: &HSTRING, value: PCWSTR) -> Option<Vec<u8>> {
    unsafe {
        let mut bytes = 0u32;
        if RegGetValueW(root, subkey, value, RRF_RT_REG_BINARY, None, None, Some(&mut bytes)) != ERROR_SUCCESS || bytes == 0 {
            return None;
        }
        let mut buffer = vec![0u8; bytes as usize];
        if RegGetValueW(root, subkey, value, RRF_RT_REG_BINARY, None, Some(buffer.as_mut_ptr() as *mut _), Some(&mut bytes)) != ERROR_SUCCESS {
            return None;
        }
        buffer.truncate(bytes as usize);
        Some(buffer)
    }
}

/// Windows keeps a path inside a known folder as the folder's GUID, such as
/// `{6D809377-6AF0-444B-8957-A3773F02200E}\App\app.exe` for Program Files.
fn expand_known_folder(path: &str) -> String {
    let Some(end) = path.find('}').filter(|_| path.starts_with('{')) else { return path.to_string() };
    let Ok(guid) = GUID::try_from(&path[1..end]) else { return path.to_string() };
    unsafe {
        match SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None) {
            Ok(folder) => {
                let base = folder.to_string().unwrap_or_default();
                CoTaskMemFree(Some(folder.0 as *const _));
                format!("{base}{}", &path[end + 1..])
            }
            Err(_) => path.to_string(),
        }
    }
}

/// The running processes this user can read, by lower-case executable path.
fn running_processes() -> HashMap<String, Vec<u32>> {
    let mut paths: HashMap<String, Vec<u32>> = HashMap::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return paths };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let mut read = false;
            if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, entry.th32ProcessID) {
                let mut buffer = [0u16; MAX_PATH as usize * 2];
                let mut size = buffer.len() as u32;
                if QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut size).is_ok() {
                    paths.entry(String::from_utf16_lossy(&buffer[..size as usize]).to_lowercase()).or_default().push(entry.th32ProcessID);
                    read = true;
                }
                let _ = CloseHandle(process);
            }
            // A process whose path Windows keeps from this user (NVIDIA's display container) is
            // known by its file name alone, kept under that name.
            if !read {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let file = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
                paths.entry(format!("?{file}")).or_default().push(entry.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    paths
}
