//! The PC's battery for its panel: level, charging, time left, the energy saver and the power mode.

use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::*;

pub struct Battery {
    pub percent: u32,
    /// Plugged in.
    pub plugged: bool,
    /// Windows' estimate of the time left on battery, in seconds.
    pub seconds_left: Option<u32>,
    /// The energy saver is on.
    pub saver: bool,
}

/// The battery, or None on a PC without one.
pub fn battery() -> Option<Battery> {
    let mut power = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut power).ok()? };
    // Flag 128: no system battery. Percent 255: unknown.
    if power.BatteryFlag & 128 != 0 || power.BatteryLifePercent > 100 {
        return None;
    }
    Some(Battery {
        percent: power.BatteryLifePercent as u32,
        plugged: power.ACLineStatus == 1,
        seconds_left: (power.BatteryLifeTime != u32::MAX && power.ACLineStatus != 1).then_some(power.BatteryLifeTime),
        saver: power.SystemStatusFlag == 1,
    })
}

/// The power mode chosen in Windows' settings (Power & battery), by the overlay it applies.
pub fn mode() -> Option<&'static str> {
    unsafe {
        let library = LoadLibraryW(w!("powrprof.dll")).ok()?;
        let get: unsafe extern "system" fn(*mut GUID) -> u32 = std::mem::transmute(GetProcAddress(library, s!("PowerGetEffectiveOverlayScheme"))?);
        let mut overlay = GUID::zeroed();
        if get(&mut overlay) != 0 {
            return None;
        }
        match overlay.to_u128() {
            0x961cc777_2547_4f9d_8174_7d86181b8a7a => Some("Meilleure efficacité énergétique"),
            0x3af9b8d9_7c97_431d_ad78_34a8bfea439f => Some("Meilleure efficacité énergétique"),
            0xded574b5_45a0_4f42_8737_46345c09c238 => Some("Performances optimales"),
            0 => Some("Équilibré"),
            _ => None,
        }
    }
}

/// "2 h 15" or "40 min".
pub fn duration(seconds: u32) -> String {
    let minutes = seconds / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}
