//! The audio visualizer: while it is on and something plays, the default output's sound is read
//! back (WASAPI loopback: everything that output plays, calls included) and cut into frequency
//! bands, shown as small bars before the title in the bar's music item. Off by default; nothing
//! is recorded or kept: the samples only feed the bands, in memory.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};

/// How many bands.
pub const BANDS: usize = 6;
const SIZE: usize = 1024;
const FILE: &str = "visualizer.json";

#[derive(Serialize, Deserialize, Default)]
struct Options {
    on: bool,
}

static LEVELS: Mutex<[f32; BANDS]> = Mutex::new([0.0; BANDS]);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// The option, read once from its file (`init`), then kept here.
static ON: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    crate::tools::save(FILE, &Options { on });
    ON.store(on, Ordering::Relaxed);
    if on {
        start();
    }
}

/// Reads the option (call once at start).
pub fn init() {
    ON.store(crate::tools::load::<Options>(FILE).on, Ordering::Relaxed);
}

/// Starts reading the output, if on and not already reading.
pub fn start() {
    if !enabled() || RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Err(e) = capture() {
            eprintln!("visualizer: {e}");
        }
        if let Ok(mut l) = LEVELS.lock() {
            *l = [0.0; BANDS];
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
}

/// Reads the output until the visualizer is turned off or nothing has played for a minute.
fn capture() -> windows::core::Result<()> {
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = client.GetMixFormat()?;
        let channels = (*format).nChannels.max(1) as usize;
        let bits = (*format).wBitsPerSample;
        let rate = (*format).nSamplesPerSec as f32;
        // Shared mode mixes in 32-bit floats (or, rarely, 16-bit integers).
        let float = bits == 32;
        let result = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, format as *const WAVEFORMATEX, None);
        CoTaskMemFree(Some(format as *const _));
        result?;
        let reader: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut ring: Vec<f32> = Vec::with_capacity(SIZE * 2);
        let mut quiet_since = Instant::now();
        let mut gain = 1.0f32;
        while enabled() {
            std::thread::sleep(Duration::from_millis(40));
            let mut got = false;
            while reader.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                reader.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                for f in 0..frames as usize {
                    let mut sum = 0.0;
                    if !silent {
                        for c in 0..channels {
                            sum += if float {
                                *(data as *const f32).add(f * channels + c)
                            } else {
                                *(data as *const i16).add(f * channels + c) as f32 / 32768.0
                            };
                        }
                    }
                    ring.push(sum / channels as f32);
                }
                reader.ReleaseBuffer(frames)?;
                got |= frames > 0 && !silent;
            }
            if ring.len() > SIZE {
                ring.drain(..ring.len() - SIZE);
            }
            if got {
                quiet_since = Instant::now();
            } else if quiet_since.elapsed() > Duration::from_secs(60) {
                break;
            }
            let mut levels = [0.0f32; BANDS];
            if got && ring.len() == SIZE {
                let raw = bands(&ring, rate);
                // A slow automatic gain, so that quiet and loud music both move the bars.
                let peak = raw.iter().cloned().fold(0.0f32, f32::max);
                gain = (gain * 0.97).max(peak * 1.1).max(1e-4);
                for (l, r) in levels.iter_mut().zip(raw) {
                    *l = (r / gain).clamp(0.0, 1.0);
                }
            }
            if let Ok(mut l) = LEVELS.lock() {
                // Rise at once, fall slowly.
                for (old, new) in l.iter_mut().zip(levels) {
                    *old = if new > *old { new } else { *old * 0.75 };
                }
            }
            if let Ok(mut last) = LAST.lock() {
                *last = Some(Instant::now());
            }
        }
        let _ = client.Stop();
    }
    Ok(())
}

/// The magnitudes of `samples` (a power of two long) by an in-place radix-2 FFT.
fn spectrum_of(samples: &[f32]) -> Vec<f32> {
    let n = samples.len();
    // A Hann window softens the edges.
    let mut re: Vec<f32> = samples.iter().enumerate().map(|(i, s)| s * (0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos())).collect();
    let mut im = vec![0.0f32; n];
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -2.0 * std::f32::consts::PI / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (angle * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
    (0..n / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).collect()
}

/// The energy of `BANDS` bands spaced evenly on a log scale from 60 Hz to 12 kHz.
fn bands(samples: &[f32], rate: f32) -> [f32; BANDS] {
    let mags = spectrum_of(samples);
    let hz = rate / samples.len() as f32;
    let (low, high) = (60.0f32, 12_000.0f32);
    let mut out = [0.0; BANDS];
    for (b, o) in out.iter_mut().enumerate() {
        let from = low * (high / low).powf(b as f32 / BANDS as f32);
        let to = low * (high / low).powf((b + 1) as f32 / BANDS as f32);
        let (i, j) = (((from / hz) as usize).max(1), ((to / hz) as usize).min(mags.len() - 1));
        let span = &mags[i..=j.max(i)];
        *o = span.iter().sum::<f32>() / span.len() as f32;
    }
    out
}

/// The bars as block characters (« ▃▅▂▇▄▁ »), while the visualizer reads sound.
pub fn spectrum() -> Option<String> {
    if !RUNNING.load(Ordering::Relaxed) || LAST.lock().ok()?.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
        return None;
    }
    const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let levels = *LEVELS.lock().ok()?;
    Some(levels.iter().map(|l| BLOCKS[((l * 7.0).round() as usize).min(7)]).collect())
}

/// Whether the bar should be redrawn often (the visualizer is reading).
pub fn running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lights_its_band() {
        let rate = 48_000.0;
        // 1 kHz: the band that holds it is the loudest.
        let tone: Vec<f32> = (0..SIZE).map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate).sin()).collect();
        let b = bands(&tone, rate);
        let loudest = (0..BANDS).max_by(|&x, &y| b[x].total_cmp(&b[y])).unwrap();
        let low = 60.0f32;
        let from = low * (200.0f32).powf(loudest as f32 / BANDS as f32);
        let to = low * (200.0f32).powf((loudest + 1) as f32 / BANDS as f32);
        assert!((from..to).contains(&1000.0), "band {loudest}: {from}–{to}");
    }
}
