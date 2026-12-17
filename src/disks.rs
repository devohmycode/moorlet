//! The PC's disks and drives, for the devices' panel: each physical disk's health as Windows'
//! storage service reports it (WMI, `MSFT_PhysicalDisk`), and each drive's free space.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, CoTaskMemFree, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::{VARIANT, VariantClear, VariantToStringAlloc};
use windows::Win32::System::Wmi::{IWbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator};
use windows::core::*;

#[derive(Clone, Debug)]
pub struct Disk {
    pub name: String,
    /// "SSD", "HDD" or "" when Windows does not say.
    pub kind: &'static str,
    /// Healthy, Warning or Unhealthy; None when Windows does not know.
    pub health: Option<Health>,
    pub size: u64,
    /// External (USB) rather than inside the PC.
    pub external: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Health {
    Good,
    Warning,
    Bad,
}

#[derive(Clone, Debug)]
pub struct Drive {
    /// "C:".
    pub letter: String,
    pub label: String,
    pub free: u64,
    pub total: u64,
}

/// The last reading and when it was made: reading the disks takes a moment, and the panel asks
/// every second.
static LAST: Mutex<Option<(Instant, Vec<Disk>, Vec<Drive>)>> = Mutex::new(None);
const KEEP: Duration = Duration::from_secs(10);

/// The physical disks and the drives, read at most every few seconds.
pub fn read() -> (Vec<Disk>, Vec<Drive>) {
    if let Ok(last) = LAST.lock()
        && let Some((at, disks, drives)) = last.as_ref()
        && at.elapsed() < KEEP
    {
        return (disks.clone(), drives.clone());
    }
    let (disks, drives) = (physical_disks().unwrap_or_default(), drives());
    if let Ok(mut last) = LAST.lock() {
        *last = Some((Instant::now(), disks.clone(), drives.clone()));
    }
    (disks, drives)
}

fn physical_disks() -> Result<Vec<Disk>> {
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let services = locator.ConnectServer(&BSTR::from("ROOT\\Microsoft\\Windows\\Storage"), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)?;
        // 10: RPC_C_AUTHN_WINNT; 0: RPC_C_AUTHZ_NONE.
        CoSetProxyBlanket(&services, 10, 0, PCWSTR::null(), RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;
        let found = services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT FriendlyName, HealthStatus, MediaType, BusType, Size FROM MSFT_PhysicalDisk"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )?;
        let mut disks = Vec::new();
        loop {
            let mut objects = [None];
            let mut returned = 0;
            if found.Next(WBEM_INFINITE, &mut objects, &mut returned).is_err() || returned == 0 {
                break;
            }
            let Some(disk) = objects[0].take() else { break };
            let text = |name: PCWSTR| -> String {
                let mut value = VARIANT::default();
                if disk.Get(name, 0, &mut value, None, None).is_err() {
                    return String::new();
                }
                let out = VariantToStringAlloc(&value)
                    .ok()
                    .map(|t| {
                        let s = t.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(t.0 as *const _));
                        s
                    })
                    .unwrap_or_default();
                let _ = VariantClear(&mut value);
                out
            };
            disks.push(Disk {
                name: text(w!("FriendlyName")).trim().to_string(),
                // MediaType 3: HDD, 4: SSD.
                kind: match text(w!("MediaType")).as_str() {
                    "3" => "HDD",
                    "4" => "SSD",
                    _ => "",
                },
                // HealthStatus 0: Healthy, 1: Warning, 2: Unhealthy.
                health: match text(w!("HealthStatus")).as_str() {
                    "0" => Some(Health::Good),
                    "1" => Some(Health::Warning),
                    "2" => Some(Health::Bad),
                    _ => None,
                },
                size: text(w!("Size")).parse().unwrap_or(0),
                // BusType 7: USB.
                external: text(w!("BusType")) == "7",
            });
        }
        Ok(disks)
    }
}

/// The fixed and removable drives with their free space.
pub fn drives() -> Vec<Drive> {
    let mut buffer = [0u16; 512];
    let length = unsafe { GetLogicalDriveStringsW(Some(&mut buffer)) } as usize;
    buffer[..length.min(buffer.len())]
        .split(|c| *c == 0)
        .filter(|root| !root.is_empty())
        .filter_map(|root| {
            let root_text = String::from_utf16_lossy(root);
            let root_wide = HSTRING::from(root_text.as_str());
            // 2: removable, 3: fixed; network, optical and RAM drives are left out.
            if !matches!(unsafe { GetDriveTypeW(&root_wide) }, 2 | 3) {
                return None;
            }
            let (mut free, mut total) = (0u64, 0u64);
            unsafe { GetDiskFreeSpaceExW(&root_wide, None, Some(&mut total), Some(&mut free)) }.ok()?;
            let mut label = [0u16; 128];
            let _ = unsafe { GetVolumeInformationW(&root_wide, Some(&mut label), None, None, None, None) };
            let end = label.iter().position(|c| *c == 0).unwrap_or(label.len());
            Some(Drive { letter: root_text.trim_end_matches('\\').to_string(), label: String::from_utf16_lossy(&label[..end]), free, total })
        })
        .collect()
}

/// "512 Go", "1 To", with a decimal comma.
pub fn size_text(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1000.0 { format!("{:.1} To", gb / 1000.0).replace(".0 ", " ").replace('.', ",") } else { format!("{gb:.0} Go") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size_text(512_110_190_592), "512 Go");
        assert_eq!(size_text(1_024_209_543_168), "1 To");
        assert_eq!(size_text(2_500_000_000_000), "2,5 To");
    }

    /// Reads the disks and drives: prints names, health and space only.
    #[test]
    #[ignore]
    fn live() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let (disks, drives) = read();
        disks.iter().for_each(|d| println!("{} {} {:?} {}", d.name, d.kind, d.health, size_text(d.size)));
        drives.iter().for_each(|d| println!("{} {} {} libres sur {}", d.letter, d.label, size_text(d.free), size_text(d.total)));
    }
}
