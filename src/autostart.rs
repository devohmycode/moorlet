//! Starting Moorlet when the user signs in to Windows.
//!
//! Windows runs every value under `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`
//! at sign-in. Moorlet keeps one value there, named "Moorlet", that holds the quoted path of its
//! executable. The registry is the only source of truth: nothing is kept in the settings file, so
//! that the Task Manager's Startup tab and Moorlet cannot disagree.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::core::*;

/// The key whose values Windows runs at sign-in.
const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// The name of Moorlet's value under `RUN`.
const NAME: PCWSTR = w!("Moorlet");

/// The command line that starts the executable at `exe`: its path between double quotes, so that
/// a path with spaces is not split.
fn command_line(exe: &std::path::Path) -> String {
    format!("\"{}\"", exe.display())
}

/// The command line of the running executable, if Windows can tell where it is.
fn wanted() -> Option<String> {
    std::env::current_exe().ok().map(|exe| command_line(&exe))
}

/// The value now under `RUN`, if there is one.
fn current() -> Option<String> {
    unsafe {
        let mut size = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, Some(&mut size)) != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        if RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, Some(data.as_mut_ptr() as *mut _), Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        let len = data.iter().position(|&c| c == 0).unwrap_or(data.len());
        Some(String::from_utf16_lossy(&data[..len]))
    }
}

/// Writes `command` as the value under `RUN`.
fn write(command: &str) {
    // The size is in bytes and counts the terminating zero.
    let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(wide.as_ptr() as *const _), (wide.len() * 2) as u32);
    }
}

/// Whether Windows starts Moorlet when the user signs in: the value exists under `Run`.
pub fn enabled() -> bool {
    current().is_some()
}

/// Starts Moorlet at sign-in, or no longer.
pub fn set(on: bool) {
    if on {
        if let Some(command) = wanted() {
            write(&command);
        }
    } else {
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME);
        }
    }
}

/// When it is on, points the value at this executable again (Moorlet moved or was rebuilt elsewhere).
pub fn refresh() {
    if let (Some(now), Some(command)) = (current(), wanted())
        && now != command
    {
        write(&command);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn quotes_a_path_with_spaces() {
        assert_eq!(command_line(Path::new("C:\\Program Files\\Moorlet\\moorlet.exe")), "\"C:\\Program Files\\Moorlet\\moorlet.exe\"");
    }

    #[test]
    fn keeps_the_path_as_it_is_between_the_quotes() {
        let line = command_line(Path::new("D:\\tools\\moorlet.exe"));
        assert!(line.starts_with("\"D:\\tools\\") && line.ends_with("moorlet.exe\""));
        assert_eq!(line.matches('"').count(), 2);
    }
}
