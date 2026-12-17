//! Sound through Core Audio: the default output's name, volume and mute; the outputs to choose
//! from; the microphone; and each application's own volume.

use windows::Win32::Foundation::{CloseHandle, PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AudioSessionStateExpired, DEVICE_STATE_ACTIVE, EDataFlow, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::*;

/// The device's name as Windows shows it, such as "Haut-parleurs (Realtek(R) Audio)".
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };

pub struct Output {
    pub name: String,
    /// From 0 to 1.
    pub volume: f32,
    pub muted: bool,
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn device() -> Result<IMMDevice> {
    unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole) }
}

fn endpoint() -> Result<IAudioEndpointVolume> {
    unsafe { device()?.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
}

/// A device's name as Windows shows it.
fn name_of(device: &IMMDevice) -> String {
    unsafe {
        device.OpenPropertyStore(STGM_READ).and_then(|store| store.GetValue(&FRIENDLY_NAME)).and_then(|value| {
            let text = PropVariantToStringAlloc(&value)?;
            let name = text.to_string().unwrap_or_default();
            CoTaskMemFree(Some(text.0 as *const _));
            Ok(name)
        })
    }
    .unwrap_or_default()
}

/// A device's identifier, the one Windows uses to choose it.
fn id_of(device: &IMMDevice) -> Option<String> {
    unsafe {
        let id = device.GetId().ok()?;
        let text = id.to_string().ok();
        CoTaskMemFree(Some(id.0 as *const _));
        text
    }
}

/// The default output device, or None when there is none.
pub fn current() -> Option<Output> {
    let device = device().ok()?;
    let volume = unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()? };
    Some(Output {
        name: name_of(&device),
        volume: unsafe { volume.GetMasterVolumeLevelScalar() }.unwrap_or(0.0),
        muted: unsafe { volume.GetMute() }.map(|m| m.as_bool()).unwrap_or(false),
    })
}

/// Sets the volume, from 0 to 1, and unmutes above zero.
pub fn set_volume(level: f32) {
    if let Ok(v) = endpoint() {
        unsafe {
            let _ = v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null());
            let _ = v.SetMute(level <= 0.0, std::ptr::null());
        }
    }
}

pub fn toggle_mute() {
    if let Ok(v) = endpoint() {
        unsafe {
            let muted = v.GetMute().map(|m| m.as_bool()).unwrap_or(false);
            let _ = v.SetMute(!muted, std::ptr::null());
        }
    }
}

// ---------- The outputs ----------

/// An output or input device to choose from.
pub struct Device {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// The active devices of a direction (outputs: `eRender`), the default one marked.
fn devices(flow: EDataFlow) -> Vec<Device> {
    let Ok(enumerator) = enumerator() else { return Vec::new() };
    let default = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) }.ok().and_then(|d| id_of(&d));
    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }) else { return Vec::new() };
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    (0..count)
        .filter_map(|i| {
            let device = unsafe { collection.Item(i) }.ok()?;
            let id = id_of(&device)?;
            Some(Device { default: default.as_deref() == Some(id.as_str()), name: name_of(&device), id })
        })
        .collect()
}

pub fn outputs() -> Vec<Device> {
    devices(eRender)
}

/// Makes `id` the default device for every use (sounds, media, calls), as the Sound settings do.
///
/// Windows offers no public way to do this: Moorlet calls `IPolicyConfig`, the interface the
/// Sound settings themselves use, which every version since Windows 7 keeps (its
/// `SetDefaultEndpoint` is the eleventh method after `IUnknown`'s three).
pub fn set_default(id: &str) {
    const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    type SetDefaultEndpoint = unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, i32) -> HRESULT;
    unsafe {
        let Ok(unknown) = CoCreateInstance::<_, IUnknown>(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) else { return };
        let mut policy = std::ptr::null_mut();
        if unknown.query(&IPOLICY_CONFIG, &mut policy).is_err() || policy.is_null() {
            return;
        }
        let vtable = *(policy as *const *const usize);
        let set: SetDefaultEndpoint = std::mem::transmute(*vtable.add(13));
        let id = HSTRING::from(id);
        // Console, multimedia and communications.
        for role in 0..3 {
            let _ = set(policy, PCWSTR(id.as_ptr()), role);
        }
        // Release the reference `query` added.
        let release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 = std::mem::transmute(*vtable.add(2));
        release(policy);
    }
}

// ---------- The microphone ----------

/// The default microphone: its name, level and mute.
pub fn microphone() -> Option<Output> {
    let device = unsafe { enumerator().ok()?.GetDefaultAudioEndpoint(eCapture, eConsole) }.ok()?;
    let volume = unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()? };
    Some(Output {
        name: name_of(&device),
        volume: unsafe { volume.GetMasterVolumeLevelScalar() }.unwrap_or(0.0),
        muted: unsafe { volume.GetMute() }.map(|m| m.as_bool()).unwrap_or(false),
    })
}

fn microphone_endpoint() -> Option<IAudioEndpointVolume> {
    unsafe { enumerator().ok()?.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok() }
}

pub fn set_microphone(level: f32) {
    if let Some(v) = microphone_endpoint() {
        unsafe {
            let _ = v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null());
        }
    }
}

pub fn toggle_microphone_mute() {
    if let Some(v) = microphone_endpoint() {
        unsafe {
            let muted = v.GetMute().map(|m| m.as_bool()).unwrap_or(false);
            let _ = v.SetMute(!muted, std::ptr::null());
        }
    }
}

// ---------- Each application's volume ----------

/// An application playing (or able to play) on the default output.
pub struct Session {
    /// Windows' identifier for this session, to find it again.
    pub id: String,
    pub name: String,
    pub volume: f32,
    pub muted: bool,
}

/// Every session of the default output that has not ended, by name.
fn session_controls() -> Vec<(IAudioSessionControl2, String)> {
    let Ok(device) = device() else { return Vec::new() };
    let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else { return Vec::new() };
    let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else { return Vec::new() };
    let count = unsafe { sessions.GetCount() }.unwrap_or(0);
    (0..count)
        .filter_map(|i| {
            let control: IAudioSessionControl2 = unsafe { sessions.GetSession(i) }.ok()?.cast().ok()?;
            if unsafe { control.GetState() }.ok()? == AudioSessionStateExpired {
                return None;
            }
            let id = unsafe {
                let text = control.GetSessionInstanceIdentifier().ok()?;
                let id = text.to_string().ok();
                CoTaskMemFree(Some(text.0 as *const _));
                id?
            };
            Some((control, id))
        })
        .collect()
}

/// The applications' sessions and their volumes, system sounds included.
pub fn sessions() -> Vec<Session> {
    session_controls()
        .into_iter()
        .filter_map(|(control, id)| {
            let volume: ISimpleAudioVolume = control.cast().ok()?;
            let name = if unsafe { control.IsSystemSoundsSession() } == S_OK {
                "Sons système".to_string()
            } else {
                session_name(&control)?
            };
            Some(Session {
                id,
                name,
                volume: unsafe { volume.GetMasterVolume() }.unwrap_or(1.0),
                muted: unsafe { volume.GetMute() }.map(|m| m.as_bool()).unwrap_or(false),
            })
        })
        .collect()
}

/// A session's name: the one it gives, else its application's.
fn session_name(control: &IAudioSessionControl2) -> Option<String> {
    let given = unsafe {
        control.GetDisplayName().ok().and_then(|text| {
            let name = text.to_string().ok();
            CoTaskMemFree(Some(text.0 as *const _));
            name
        })
    };
    // Some give a resource reference ("@%SystemRoot%\…"), which is no name to show.
    if let Some(name) = given.filter(|n| !n.is_empty() && !n.starts_with('@')) {
        return Some(name);
    }
    let pid = unsafe { control.GetProcessId() }.ok()?;
    let path = process_path(pid)?;
    Some(crate::apps::display_name(&path))
}

fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut size).is_ok();
        let _ = CloseHandle(process);
        found.then(|| String::from_utf16_lossy(&buffer[..size as usize]))
    }
}

/// Sets session `id`'s volume, from 0 to 1, and unmutes it above zero.
pub fn set_session_volume(id: &str, level: f32) {
    for (control, session) in session_controls() {
        if session == id
            && let Ok(volume) = control.cast::<ISimpleAudioVolume>()
        {
            unsafe {
                let _ = volume.SetMasterVolume(level.clamp(0.0, 1.0), std::ptr::null());
                let _ = volume.SetMute(level <= 0.0, std::ptr::null());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists what the panel shows, without changing anything: prints names and levels only.
    #[test]
    #[ignore]
    fn live() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        outputs().iter().for_each(|d| println!("sortie : {}{}", d.name, if d.default { " (par défaut)" } else { "" }));
        if let Some(m) = microphone() {
            println!("micro : {} {:.0} %{}", m.name, m.volume * 100.0, if m.muted { " coupé" } else { "" });
        }
        sessions().iter().for_each(|s| println!("appli : {} {:.0} %", s.name, s.volume * 100.0));
    }
}
