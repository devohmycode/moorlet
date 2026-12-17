//! Windows' performance counters that Moorlet shows with the hardware: how busy each drive is,
//! what the network receives and sends, and the temperatures of the ACPI thermal zones.
//!
//! Counters are named in English (`PdhAddEnglishCounterW`): their local names differ with
//! Windows' language. A rate needs two samples: the query is sampled at most once a second, the
//! first reading after it starts gives nothing yet.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::System::Performance::*;
use windows::core::{PCWSTR, w};

/// Values above 100 % are kept (a drive's idle time can read past it): `PDH_FMT_NOCAP100`.
const NO_CAP: u32 = 0x8000;

struct Query {
    query: PDH_HQUERY,
    disk_idle: Option<PDH_HCOUNTER>,
    received: Option<PDH_HCOUNTER>,
    sent: Option<PDH_HCOUNTER>,
    thermal: Option<PDH_HCOUNTER>,
    sampled: Option<Instant>,
    /// Samples taken: rates are known from the second.
    samples: u32,
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

thread_local! {
    static QUERY: RefCell<Option<Option<Query>>> = const { RefCell::new(None) };
}

fn open() -> Option<Query> {
    let mut query = PDH_HQUERY::default();
    if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
        return None;
    }
    let add = |path: PCWSTR| {
        let mut counter = PDH_HCOUNTER::default();
        (unsafe { PdhAddEnglishCounterW(query, path, 0, &mut counter) } == 0).then_some(counter)
    };
    Some(Query {
        query,
        disk_idle: add(w!(r"\LogicalDisk(*)\% Idle Time")),
        received: add(w!(r"\Network Interface(*)\Bytes Received/sec")),
        sent: add(w!(r"\Network Interface(*)\Bytes Sent/sec")),
        thermal: add(w!(r"\Thermal Zone Information(*)\High Precision Temperature")),
        sampled: None,
        samples: 0,
    })
}

/// Each instance's value of `counter`, by name.
fn values(counter: PDH_HCOUNTER, format: u32) -> Vec<(String, f64)> {
    let (mut size, mut count) = (0u32, 0u32);
    let status = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT(PDH_FMT_DOUBLE.0 | format), &mut size, &mut count, None) };
    if status != PDH_MORE_DATA || size == 0 {
        return Vec::new();
    }
    // The items, then the names they point to, in one buffer.
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    let items = buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
    if unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT(PDH_FMT_DOUBLE.0 | format), &mut size, &mut count, Some(items)) } != 0 {
        return Vec::new();
    }
    let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
    items
        .iter()
        // CStatus 0 or 1 (PDH_CSTATUS_VALID_DATA, PDH_CSTATUS_NEW_DATA): a value to read.
        .filter(|item| item.FmtValue.CStatus <= 1)
        .map(|item| (unsafe { item.szName.to_string() }.unwrap_or_default(), unsafe { item.FmtValue.Anonymous.doubleValue }))
        .collect()
}

/// The counters' readings.
#[derive(Clone, Default)]
pub struct Readings {
    /// Each drive's busy share, in percent, by letter ("C:"), in order.
    pub drives: Vec<(String, u32)>,
    /// Bytes per second received and sent through every network adapter.
    pub network: Option<(f64, f64)>,
    /// Each thermal zone's temperature, in degrees Celsius, by its ACPI name.
    pub zones: Vec<(String, f64)>,
}

/// The counters now, sampled at most once a second (the readings in between repeat).
pub fn readings() -> Readings {
    thread_local! {
        static LAST: RefCell<Readings> = RefCell::new(Readings::default());
    }
    QUERY.with(|cell| {
        let mut cell = cell.borrow_mut();
        let Some(q) = cell.get_or_insert_with(open).as_mut() else { return Readings::default() };
        if q.sampled.is_some_and(|at| at.elapsed() < Duration::from_millis(900)) {
            return LAST.with(|l| l.borrow().clone());
        }
        if unsafe { PdhCollectQueryData(q.query) } != 0 {
            return Readings::default();
        }
        q.sampled = Some(Instant::now());
        q.samples += 1;
        let mut now = Readings::default();
        if q.samples >= 2 {
            if let Some(c) = q.disk_idle {
                let mut drives: Vec<(String, u32)> = values(c, NO_CAP)
                    .into_iter()
                    .filter(|(name, _)| name.len() == 2 && name.ends_with(':'))
                    .map(|(name, idle)| (name, (100.0 - idle).clamp(0.0, 100.0).round() as u32))
                    .collect();
                drives.sort();
                now.drives = drives;
            }
            if let (Some(r), Some(s)) = (q.received, q.sent) {
                let sum = |c| values(c, 0).iter().map(|(_, v)| v.max(0.0)).sum::<f64>();
                now.network = Some((sum(r), sum(s)));
            }
        }
        if let Some(c) = q.thermal {
            // Tenths of a kelvin. Zones that read nothing sensible (some firmware leave them at 0)
            // are left out.
            now.zones = values(c, 0)
                .into_iter()
                .map(|(name, tenths)| (name, tenths / 10.0 - 273.15))
                .filter(|(_, c)| (1.0..150.0).contains(c))
                .collect();
        }
        LAST.with(|l| *l.borrow_mut() = now.clone());
        now
    })
}

#[cfg(test)]
mod tests {
    /// Depends on the PC: run it with `cargo test perf -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reads_this_pcs_counters() {
        let _ = super::readings();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let r = super::readings();
        println!("drives {:?}\nnetwork {:?}\nzones {:?}", r.drives, r.network, r.zones);
        assert!(!r.drives.is_empty(), "no drive read");
        assert!(r.network.is_some(), "no network read");
    }
}
