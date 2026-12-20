//! One Moorlet at a time in a session: two would each hold the screen's strips, hide the taskbar
//! and write the same settings. A named mutex marks the running one; the next start finds it and
//! ends, whether it is the installed copy or a build.

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

/// Holds the mark while Moorlet runs; Windows lets it go when the process ends.
pub struct Instance(#[allow(dead_code)] HANDLE);

/// Takes the mark: none when another Moorlet holds it. A restart (`waiting`) gives the run it
/// follows ten seconds to let it go.
pub fn claim(waiting: bool) -> Option<Instance> {
    let tries = if waiting { 50 } else { 1 };
    for attempt in 0..tries {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        unsafe {
            let Ok(handle) = CreateMutexW(None, false, w!("Local\\Moorlet.SingleInstance")) else { continue };
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return Some(Instance(handle));
            }
            let _ = CloseHandle(handle);
        }
    }
    None
}
