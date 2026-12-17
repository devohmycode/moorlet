//! Hardware readings for the menu bar: processor and memory use, the NVIDIA graphics card's
//! temperature, and the processor's temperature when HWiNFO shares its sensors.
//!
//! Windows gives an ordinary application no processor temperature: like Glassline, Moorlet reads
//! it from HWiNFO's shared memory when HWiNFO runs with "Shared Memory Support" on.
//! The graphics card is read through NVML, the NVIDIA driver's library, only on mains power and
//! every few seconds: on a laptop, asking for it wakes the card from its sleep, which costs battery.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::*;

/// How often the graphics card is asked for its temperature.
const GPU_EVERY: Duration = Duration::from_secs(5);

thread_local! {
    /// The last processor reading and when it was taken: the bar and the panel share it.
    static CPU_LAST: Cell<Option<(Instant, Option<u32>)>> = const { Cell::new(None) };
    /// The processor's idle and total times at the last reading.
    static CPU_TIMES: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    /// NVML's first GPU, once loaded (None: no NVIDIA driver, or no card).
    static NVML: RefCell<Option<Option<Nvml>>> = const { RefCell::new(None) };
    /// The last graphics card temperature and when it was read.
    static GPU_LAST: Cell<Option<(Instant, Option<u32>)>> = const { Cell::new(None) };
}

/// Temperatures are shown in degrees Fahrenheit rather than Celsius (`Settings::fahrenheit`).
pub static FAHRENHEIT: AtomicBool = AtomicBool::new(false);
/// Network rates are shown in megabits rather than megabytes a second (`Settings::rate_in_bits`).
pub static RATE_IN_BITS: AtomicBool = AtomicBool::new(false);

/// A temperature in the unit chosen, such as "62 °C" or "144 °F".
pub fn temperature(celsius: f64) -> String {
    if FAHRENHEIT.load(Ordering::Relaxed) { format!("{:.0} °F", celsius * 9.0 / 5.0 + 32.0) } else { format!("{celsius:.0} °C") }
}

/// A temperature in the unit chosen, as a number (for alert levels).
pub fn in_unit(celsius: f64) -> f64 {
    if FAHRENHEIT.load(Ordering::Relaxed) { celsius * 9.0 / 5.0 + 32.0 } else { celsius }
}

/// The temperature unit chosen: "°C" or "°F".
pub fn temperature_unit() -> &'static str {
    if FAHRENHEIT.load(Ordering::Relaxed) { "°F" } else { "°C" }
}

/// A network rate in the unit chosen, with a decimal comma: "1,2 Mo/s" or "9,6 Mb/s"; under one
/// mega, in kilo ("350 Ko/s").
pub fn rate(bytes_per_second: f64) -> String {
    let bits = RATE_IN_BITS.load(Ordering::Relaxed);
    let value = if bits { bytes_per_second * 8.0 } else { bytes_per_second };
    let (unit_k, unit_m) = if bits { ("kb/s", "Mb/s") } else { ("Ko/s", "Mo/s") };
    let text = if value >= 1e6 { format!("{:.1} {unit_m}", value / 1e6) } else { format!("{:.0} {unit_k}", value / 1e3) };
    text.replace('.', ",")
}

/// A network rate in mega of the unit chosen (Mo/s or Mb/s), as a number (for alert levels).
pub fn rate_in_unit(bytes_per_second: f64) -> f64 {
    if RATE_IN_BITS.load(Ordering::Relaxed) { bytes_per_second * 8.0 / 1e6 } else { bytes_per_second / 1e6 }
}

/// The rate unit chosen: "Mo/s" or "Mb/s".
pub fn rate_unit() -> &'static str {
    if RATE_IN_BITS.load(Ordering::Relaxed) { "Mb/s" } else { "Mo/s" }
}

/// The hardware readings, each shown or not on the bar and in the resources panel: key and name.
pub const ELEMENTS: [(&str, &str); 6] =
    [("cpu", "Processeur"), ("ram", "Mémoire"), ("gpu", "Carte graphique"), ("disks", "Disques"), ("network", "Réseau"), ("temps", "Températures")];

/// What the bar shows of the hardware: the readings on it (keys of `ELEMENTS`) and whether the
/// drives show how full they are rather than how busy (`Settings::hw_bar`, `disk_space`).
pub static BAR: std::sync::Mutex<(Vec<String>, bool)> = std::sync::Mutex::new((Vec::new(), false));

/// The readings to show on the bar, among those chosen, such as "CPU 12 %  RAM 54 %  GPU 49 °C";
/// parts without a source are left out.
pub fn readings() -> String {
    let (shown, disk_space) = BAR.lock().map(|b| b.clone()).unwrap_or_default();
    let on = |key: &str| shown.iter().any(|k| k == key);
    let mut parts = Vec::new();
    if on("cpu") {
        match (cpu_percent(), cpu_temperature()) {
            (Some(p), Some(t)) => parts.push(format!("CPU {p} % {}", temperature(t as f64))),
            (Some(p), None) => parts.push(format!("CPU {p} %")),
            _ => {}
        }
    }
    if on("ram")
        && let Some(m) = memory_percent()
    {
        parts.push(format!("RAM {m} %"));
    }
    if on("gpu")
        && let Some(t) = gpu_temperature()
    {
        parts.push(format!("GPU {}", temperature(t as f64)));
    }
    let counters = (on("disks") || on("network") || on("temps")).then(crate::perf::readings).unwrap_or_default();
    if on("disks") {
        if disk_space {
            // How full the drive Windows starts from is.
            let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
            if let Some(d) = crate::disks::drives().into_iter().find(|d| d.letter.eq_ignore_ascii_case(&system)).filter(|d| d.total > 0) {
                parts.push(format!("{system} {:.0} %", (d.total - d.free) as f64 * 100.0 / d.total as f64));
            }
        } else if let Some(busy) = counters.drives.iter().map(|d| d.1).max() {
            parts.push(format!("Disque {busy} %"));
        }
    }
    if on("network")
        && let Some((down, up)) = counters.network
    {
        parts.push(format!("↓ {}  ↑ {}", rate(down), rate(up)));
    }
    if on("temps") {
        // The hottest of the temperatures known.
        let hottest = [cpu_temperature().map(f64::from), gpu_temperature().map(f64::from)]
            .into_iter()
            .flatten()
            .chain(counters.zones.iter().map(|z| z.1))
            .reduce(f64::max);
        if let Some(t) = hottest {
            parts.push(format!("Temp. {}", temperature(t)));
        }
    }
    parts.join("   ")
}

fn ticks(t: FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}

/// The share of time the processors were busy, measured over about a second at least.
fn cpu_percent() -> Option<u32> {
    if let Some((at, value)) = CPU_LAST.get()
        && at.elapsed() < Duration::from_millis(900)
    {
        return value;
    }
    let value = cpu_busy();
    CPU_LAST.set(Some((Instant::now(), value)));
    value
}

/// The share of time the processors were busy since the last reading.
fn cpu_busy() -> Option<u32> {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
    // Kernel time includes idle time.
    let (idle, total) = (ticks(idle), ticks(kernel) + ticks(user));
    let (last_idle, last_total) = CPU_TIMES.replace((idle, total));
    let (d_idle, d_total) = (idle.saturating_sub(last_idle), total.saturating_sub(last_total));
    if last_total == 0 || d_total == 0 {
        return None;
    }
    Some(((d_total - d_idle.min(d_total)) * 100 / d_total) as u32)
}

/// The higher of the processor's and the memory's use, in percent (the same readings as `readings`).
pub fn peak() -> Option<u32> {
    match (cpu_percent(), memory_percent()) {
        (Some(c), Some(m)) => Some(c.max(m)),
        (c, m) => c.or(m),
    }
}

fn memory_percent() -> Option<u32> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut status).ok()? };
    Some(status.dwMemoryLoad)
}

fn on_mains() -> bool {
    let mut power = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut power).is_ok() && power.ACLineStatus == 1 }
}

/// NVML's entry points for the first graphics card.
struct Nvml {
    _library: HMODULE,
    device: *mut core::ffi::c_void,
    temperature: unsafe extern "system" fn(*mut core::ffi::c_void, u32, *mut u32) -> i32,
    /// nvmlDeviceGetUtilizationRates: the card's and its memory's busy shares.
    utilization: Option<unsafe extern "system" fn(*mut core::ffi::c_void, *mut [u32; 2]) -> i32>,
    /// nvmlDeviceGetMemoryInfo: total, free and used bytes.
    memory: Option<unsafe extern "system" fn(*mut core::ffi::c_void, *mut [u64; 3]) -> i32>,
    name: String,
}

fn load_nvml() -> Option<Nvml> {
    unsafe {
        let library = LoadLibraryW(w!("nvml.dll")).ok()?;
        let init: unsafe extern "system" fn() -> i32 = std::mem::transmute(GetProcAddress(library, s!("nvmlInit_v2"))?);
        let handle_by_index: unsafe extern "system" fn(u32, *mut *mut core::ffi::c_void) -> i32 =
            std::mem::transmute(GetProcAddress(library, s!("nvmlDeviceGetHandleByIndex_v2"))?);
        let temperature = std::mem::transmute(GetProcAddress(library, s!("nvmlDeviceGetTemperature"))?);
        let utilization = GetProcAddress(library, s!("nvmlDeviceGetUtilizationRates")).map(|f| std::mem::transmute(f));
        let memory = GetProcAddress(library, s!("nvmlDeviceGetMemoryInfo")).map(|f| std::mem::transmute(f));
        let get_name: Option<unsafe extern "system" fn(*mut core::ffi::c_void, *mut u8, u32) -> i32> =
            GetProcAddress(library, s!("nvmlDeviceGetName")).map(|f| std::mem::transmute(f));
        if init() != 0 {
            return None;
        }
        let mut device = std::ptr::null_mut();
        if handle_by_index(0, &mut device) != 0 {
            return None;
        }
        let mut name = [0u8; 96];
        let name = match get_name {
            Some(get) if get(device, name.as_mut_ptr(), name.len() as u32) == 0 => {
                let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
                String::from_utf8_lossy(&name[..end]).into_owned()
            }
            _ => String::new(),
        };
        Some(Nvml { _library: library, device, temperature, utilization, memory, name })
    }
}

/// The graphics card's temperature, read at most every `GPU_EVERY`, and only on mains power.
fn gpu_temperature() -> Option<u32> {
    if !on_mains() {
        return None;
    }
    if let Some((at, value)) = GPU_LAST.get()
        && at.elapsed() < GPU_EVERY
    {
        return value;
    }
    let value = NVML.with(|nvml| {
        let mut nvml = nvml.borrow_mut();
        let nvml = nvml.get_or_insert_with(load_nvml).as_ref()?;
        let mut celsius = 0u32;
        // Sensor 0: the GPU die.
        (unsafe { (nvml.temperature)(nvml.device, 0, &mut celsius) } == 0).then_some(celsius)
    });
    GPU_LAST.set(Some((Instant::now(), value)));
    value
}

/// The processor's package temperature from HWiNFO's shared memory, when HWiNFO shares it.
fn cpu_temperature() -> Option<u32> {
    unsafe {
        let mapping = OpenFileMappingW(FILE_MAP_READ.0, false, w!("Global\\HWiNFO_SENS_SM2")).ok()?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        let found = if view.Value.is_null() { None } else { hwinfo_cpu_temperature(view.Value as *const u8) };
        if !view.Value.is_null() {
            let _ = UnmapViewOfFile(view);
        }
        let _ = CloseHandle(mapping);
        found
    }
}

/// Reads HWiNFO's sensor block: a header ('HWiS' signature, then the offset, size and count of the
/// reading entries), and readings of a type (1 for a temperature), labels and a double value.
unsafe fn hwinfo_cpu_temperature(base: *const u8) -> Option<u32> {
    unsafe {
        let u32_at = |offset: usize| std::ptr::read_unaligned(base.add(offset) as *const u32);
        if u32_at(0) != u32::from_le_bytes(*b"SiWH") {
            return None;
        }
        // Header: signature, version, revision, poll time (8), sensor offset, size, count,
        // reading offset, size, count.
        let (offset, size, count) = (u32_at(32) as usize, u32_at(36) as usize, u32_at(40) as usize);
        let label = |entry: *const u8, at: usize| {
            let bytes = std::slice::from_raw_parts(entry.add(at), 128);
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(128);
            String::from_utf8_lossy(&bytes[..end]).to_lowercase()
        };
        for i in 0..count.min(4096) {
            let entry = base.add(offset + i * size);
            // Reading: type (4), sensor index (4), id (4), original label (128), user label (128),
            // unit (16), value (8)…
            if std::ptr::read_unaligned(entry as *const u32) != 1 {
                continue;
            }
            let name = label(entry, 12);
            if name.contains("cpu package") || name.contains("tctl/tdie") || name == "cpu (tctl/tdie)" {
                let value = std::ptr::read_unaligned(entry.add(12 + 128 + 128 + 16) as *const f64);
                return Some(value.round().max(0.0) as u32);
            }
        }
        None
    }
}

/// The graphics card for the resources panel.
pub struct Gpu {
    pub name: String,
    pub temperature: Option<u32>,
    /// Busy share, in percent.
    pub load: Option<u32>,
    /// Used and total memory, in bytes.
    pub memory: Option<(u64, u64)>,
}

/// Everything the resources panel shows.
pub struct Details {
    pub cpu: Option<u32>,
    pub cpu_temperature: Option<u32>,
    /// Used and total memory, in bytes, and the share used.
    pub memory: Option<(u64, u64, u32)>,
    /// None without an NVIDIA card, or on battery, where it is not woken.
    pub gpu: Option<Gpu>,
    pub on_battery: bool,
    /// Time since Windows started, in seconds.
    pub uptime: u64,
}

pub fn details() -> Details {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let memory = unsafe { GlobalMemoryStatusEx(&mut status) }
        .is_ok()
        .then(|| (status.ullTotalPhys - status.ullAvailPhys, status.ullTotalPhys, status.dwMemoryLoad));
    let on_battery = !on_mains();
    let gpu = if on_battery {
        None
    } else {
        let temperature = gpu_temperature();
        NVML.with(|nvml| {
            let mut nvml = nvml.borrow_mut();
            let nvml = nvml.get_or_insert_with(load_nvml).as_ref()?;
            let load = nvml.utilization.and_then(|f| {
                let mut rates = [0u32; 2];
                (unsafe { f(nvml.device, &mut rates) } == 0).then_some(rates[0])
            });
            let memory = nvml.memory.and_then(|f| {
                let mut info = [0u64; 3];
                (unsafe { f(nvml.device, &mut info) } == 0).then_some((info[2], info[0]))
            });
            Some(Gpu { name: nvml.name.clone(), temperature, load, memory })
        })
    };
    Details {
        cpu: cpu_percent(),
        cpu_temperature: cpu_temperature(),
        memory,
        gpu,
        on_battery,
        uptime: unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } / 1000,
    }
}
