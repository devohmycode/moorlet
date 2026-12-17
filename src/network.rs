//! The network panel's facts: the connection to the Internet (its name, Wi-Fi or Ethernet, its
//! signal), and the Wi-Fi radio, which the panel can switch on and off.
//!
//! The radio is asked through Windows.Devices.Radios, whose calls complete on the thread pool:
//! they run on a thread of their own, never blocking the panel's thread on a WinRT wait.

use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

/// The connection Windows uses for the Internet.
pub struct Connection {
    /// The network's name (a Wi-Fi network's SSID); None without a connection.
    pub name: Option<String>,
    pub wifi: bool,
    pub internet: bool,
    /// Wi-Fi signal bars, 0 to 5.
    pub bars: Option<u8>,
}

pub fn connection() -> Connection {
    let none = Connection { name: None, wifi: false, internet: false, bars: None };
    let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else { return none };
    let level = profile.GetNetworkConnectivityLevel().unwrap_or(NetworkConnectivityLevel::None);
    let wifi = profile.IsWlanConnectionProfile().unwrap_or(false);
    Connection {
        name: profile.ProfileName().ok().map(|n| n.to_string()).filter(|n| !n.is_empty()),
        wifi,
        internet: level == NetworkConnectivityLevel::InternetAccess,
        bars: if wifi { profile.GetSignalBars().ok().and_then(|b| b.Value().ok()) } else { None },
    }
}

/// Runs `work` on a thread in the multithreaded apartment and waits for its answer.
fn on_pool<T: Send + 'static>(work: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    std::thread::spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        work()
    })
    .join()
    .ok()
    .flatten()
}

fn wifi_radio() -> Option<Radio> {
    let radios = Radio::GetRadiosAsync().ok()?.join().ok()?;
    radios.into_iter().find(|r| r.Kind().ok() == Some(RadioKind::WiFi))
}

/// Whether the Wi-Fi radio is on; None on a PC without one.
pub fn wifi_on() -> Option<bool> {
    on_pool(|| Some(wifi_radio()?.State().ok()? == RadioState::On))
}

/// Switches the Wi-Fi radio on or off (Windows may refuse; nothing changes then).
pub fn set_wifi(on: bool) {
    std::thread::spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let _ = Radio::RequestAccessAsync().and_then(|a| a.join());
        if let Some(radio) = wifi_radio()
            && let Ok(op) = radio.SetStateAsync(if on { RadioState::On } else { RadioState::Off })
        {
            let _ = op.join();
        }
    });
}

/// A Wi-Fi network in range.
#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    /// Its name (SSID); empty when Windows hides it (see `wifi_networks`).
    pub ssid: String,
    /// Its signal, 0 to 100.
    pub signal: u32,
    pub secured: bool,
    pub connected: bool,
    /// The saved profile to join it with; None for a network never joined.
    pub profile: Option<String>,
}

/// The Wi-Fi networks in range, the connected one first, then by signal; once each. Without
/// access to the location, Windows gives their names empty: the caller says so.
pub fn wifi_networks() -> Vec<Network> {
    use windows::Win32::NetworkManagement::WiFi::*;
    let Some((client, interface)) = wlan() else { return Vec::new() };
    let mut networks: Vec<Network> = Vec::new();
    unsafe {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        if WlanGetAvailableNetworkList(client.0, &interface, 0, None, &mut list) == 0 && !list.is_null() {
            let count = (*list).dwNumberOfItems as usize;
            let items = std::slice::from_raw_parts((*list).Network.as_ptr(), count);
            for item in items {
                let len = (item.dot11Ssid.uSSIDLength as usize).min(32);
                let ssid = String::from_utf8_lossy(&item.dot11Ssid.ucSSID[..len]).to_string();
                let profile = String::from_utf16_lossy(&item.strProfileName).trim_end_matches('\0').to_string();
                let network = Network {
                    ssid,
                    signal: item.wlanSignalQuality,
                    secured: item.bSecurityEnabled.as_bool(),
                    connected: item.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                    profile: (item.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0 && !profile.is_empty()).then_some(profile),
                };
                merge(&mut networks, network);
            }
            WlanFreeMemory(list as *const _);
        }
    }
    networks.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.signal.cmp(&a.signal)));
    networks
}

/// Adds `network` to `networks`, or into the entry of the same name: Windows lists a network once
/// per saved profile and once without; the entry keeps the profile, the connection and the
/// strongest signal.
fn merge(networks: &mut Vec<Network>, network: Network) {
    match networks.iter_mut().find(|n| !n.ssid.is_empty() && n.ssid == network.ssid) {
        Some(known) => {
            known.signal = known.signal.max(network.signal);
            known.connected |= network.connected;
            if known.profile.is_none() || network.connected {
                known.profile = network.profile.or(known.profile.take());
            }
        }
        None => networks.push(network),
    }
}

/// The Wi-Fi client handle, closed when dropped.
struct Client(windows::Win32::Foundation::HANDLE);

impl Drop for Client {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::NetworkManagement::WiFi::WlanCloseHandle(self.0, None);
        }
    }
}

/// A Wi-Fi client and the first Wi-Fi interface's id.
fn wlan() -> Option<(Client, windows::core::GUID)> {
    use windows::Win32::NetworkManagement::WiFi::*;
    unsafe {
        let (mut version, mut handle) = (0u32, windows::Win32::Foundation::HANDLE::default());
        if WlanOpenHandle(2, None, &mut version, &mut handle) != 0 {
            return None;
        }
        let client = Client(handle);
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        if WlanEnumInterfaces(client.0, None, &mut list) != 0 || list.is_null() {
            return None;
        }
        let interface = ((*list).dwNumberOfItems > 0).then(|| (*list).InterfaceInfo[0].InterfaceGuid);
        WlanFreeMemory(list as *const _);
        Some((client, interface?))
    }
}

/// Asks the Wi-Fi interface to look for networks again; the list is fresher a few seconds later.
pub fn scan() {
    std::thread::spawn(|| {
        if let Some((client, interface)) = wlan() {
            unsafe {
                let _ = windows::Win32::NetworkManagement::WiFi::WlanScan(client.0, &interface, None, None, None);
            }
        }
    });
}

/// Joins the network saved as `profile`.
pub fn join(profile: String) {
    use windows::Win32::NetworkManagement::WiFi::*;
    std::thread::spawn(move || {
        let Some((client, interface)) = wlan() else { return };
        let name = windows::core::HSTRING::from(profile);
        let parameters = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: windows::core::PCWSTR(name.as_ptr()),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_any,
            dwFlags: 0,
        };
        unsafe {
            let _ = WlanConnect(client.0, &interface, &parameters, None);
        }
    });
}

/// Leaves the Wi-Fi network in use.
pub fn leave() {
    std::thread::spawn(|| {
        if let Some((client, interface)) = wlan() {
            unsafe {
                let _ = windows::Win32::NetworkManagement::WiFi::WlanDisconnect(client.0, &interface, None);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(ssid: &str, signal: u32, connected: bool, profile: Option<&str>) -> Network {
        Network { ssid: ssid.into(), signal, secured: true, connected, profile: profile.map(Into::into) }
    }

    #[test]
    fn lists_each_network_once() {
        let mut list = Vec::new();
        merge(&mut list, network("Maison", 40, false, None));
        merge(&mut list, network("Maison", 70, true, Some("Maison")));
        merge(&mut list, network("", 20, false, None));
        merge(&mut list, network("", 30, false, None));
        assert_eq!(list.len(), 3);
        assert_eq!(list[0], network("Maison", 70, true, Some("Maison")));
    }
}
