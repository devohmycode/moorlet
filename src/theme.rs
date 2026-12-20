//! Dynamic themes: the colour the panels use for their switches, gauges and highlights. By
//! default Windows' accent colour; it can follow the cover of what is playing, the wallpaper
//! (read from its file on this PC), or be fixed. The colour is worked out in the background and
//! kept, so that drawing a panel never waits for it. The choice is kept in `theme.json`.

use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, IStream};

use crate::panel::{Button, Row};
use crate::tools::{self, Tool};
use windows::Win32::Foundation::HWND;

pub const TOOL: Tool = Tool { key: "theme", glyph: '\u{E790}', name: "Teinte des panneaux", rows, toggle, command };

const FILE: &str = "theme.json";

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug, Default)]
enum Source {
    #[default]
    Windows,
    Cover,
    Wallpaper,
    Fixed,
}

#[derive(Clone, Copy, Serialize, Deserialize, Default)]
struct Options {
    source: Source,
    #[serde(default)]
    fixed: [u8; 3],
}

/// The fixed colours offered.
const SWATCHES: [[u8; 3]; 8] = [[0x4C, 0xC2, 0xFF], [0x8E, 0x7C, 0xFF], [0xFF, 0x6B, 0x9A], [0xFF, 0x8A, 0x3D], [0xF5, 0xC5, 0x18], [0x4C, 0xD9, 0x64], [0x2E, 0xC4, 0xB6], [0xB0, 0xB8, 0xC4]];

/// The colour worked out for the current source, as RGB.
static COLOUR: Mutex<Option<[u8; 3]>> = Mutex::new(None);
static OPTIONS: Mutex<Option<Options>> = Mutex::new(None);

fn options() -> Options {
    let mut o = OPTIONS.lock().unwrap_or_else(|e| e.into_inner());
    *o.get_or_insert_with(|| tools::load(FILE))
}

fn set_options(new: Options) {
    tools::save(FILE, &new);
    if let Ok(mut o) = OPTIONS.lock() {
        *o = Some(new);
    }
    if let Ok(mut c) = COLOUR.lock() {
        *c = (new.source == Source::Fixed).then_some(new.fixed);
    }
}

/// The panels' colour for a `dark` or light tint, when it is not Windows' accent.
pub fn colour(dark: bool) -> Option<D2D1_COLOR_F> {
    let o = options();
    let rgb = match o.source {
        Source::Windows => return None,
        Source::Fixed => o.fixed,
        _ => (*COLOUR.lock().ok()?)?,
    };
    Some(fit(rgb, dark))
}

/// `rgb` made usable on the panels: saturated enough, light on a dark tint, darker on a light one.
fn fit(rgb: [u8; 3], dark: bool) -> D2D1_COLOR_F {
    let (h, s, _) = hsl(rgb);
    let (r, g, b) = from_hsl(h, s.max(0.45), if dark { 0.68 } else { 0.42 });
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

fn hsl([r, g, b]: [u8; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } / 6.0;
    (h, s, l)
}

fn from_hsl(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0))
}

/// The most telling colour of a picture's pixels (BGRA): the average of its colourful pixels,
/// each weighted by its saturation; plain grey when it has none.
pub fn dominant(bgra: &[u8]) -> [u8; 3] {
    let (mut r, mut g, mut b, mut weight) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for px in bgra.as_chunks::<4>().0 {
        let rgb = [px[2], px[1], px[0]];
        let (_, s, l) = hsl(rgb);
        if !(0.12..=0.9).contains(&l) {
            continue;
        }
        let w = s * s + 0.01;
        r += rgb[0] as f32 * w;
        g += rgb[1] as f32 * w;
        b += rgb[2] as f32 * w;
        weight += w;
    }
    if weight == 0.0 {
        return [0x90, 0x98, 0xA0];
    }
    [(r / weight) as u8, (g / weight) as u8, (b / weight) as u8]
}

/// A picture's pixels, scaled down to 24 × 24, as BGRA.
fn small_pixels(factory: &IWICImagingFactory, decoder: &IWICBitmapDecoder) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let frame = decoder.GetFrame(0)?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, 24, 24, WICBitmapInterpolationModeFant)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(&scaler, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut pixels = vec![0u8; 24 * 24 * 4];
        converter.CopyPixels(std::ptr::null(), 24 * 4, &mut pixels)?;
        Ok(pixels)
    }
}

fn factory() -> windows::core::Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// The wallpaper's colour, from its file.
fn wallpaper() -> Option<[u8; 3]> {
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
    let mut path = [0u16; 520];
    unsafe {
        SystemParametersInfoW(SPI_GETDESKWALLPAPER, path.len() as u32, Some(path.as_mut_ptr() as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()?;
        let end = path.iter().position(|&c| c == 0).unwrap_or(path.len());
        if end == 0 {
            return None;
        }
        let f = factory().ok()?;
        let decoder = f.CreateDecoderFromFilename(windows::core::PCWSTR(path.as_ptr()), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        Some(dominant(&small_pixels(&f, &decoder).ok()?))
    }
}

/// The cover of what is playing, its colour; the title it belongs to.
fn cover() -> Option<(String, [u8; 3])> {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager;
    use windows::Win32::System::WinRT::CreateStreamOverRandomAccessStream;
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().ok()?.join().ok()?;
    let session = manager.GetCurrentSession().ok()?;
    let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = props.Title().ok()?.to_string_lossy();
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    unsafe {
        let stream: IStream = CreateStreamOverRandomAccessStream(&stream).ok()?;
        let f = factory().ok()?;
        let decoder = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        Some((title, dominant(&small_pixels(&f, &decoder).ok()?)))
    }
}

/// Keeps the colour up to date in the background (call once).
pub fn start() {
    std::thread::spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut last_title = String::new();
        let mut wallpaper_ticks = 0u32;
        loop {
            let o = options();
            match o.source {
                Source::Cover => {
                    let playing = crate::media::current().map(|m| m.title).unwrap_or_default();
                    if playing != last_title {
                        let colour = cover().map(|(t, c)| {
                            last_title = t;
                            c
                        });
                        if colour.is_none() {
                            last_title = playing;
                        }
                        if let Ok(mut c) = COLOUR.lock() {
                            *c = colour;
                        }
                    }
                }
                Source::Wallpaper => {
                    if wallpaper_ticks.is_multiple_of(30) {
                        let colour = wallpaper();
                        if let Ok(mut c) = COLOUR.lock() {
                            *c = colour;
                        }
                    }
                    wallpaper_ticks = wallpaper_ticks.wrapping_add(1);
                }
                _ => {
                    last_title.clear();
                    wallpaper_ticks = 0;
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

const SOURCE: usize = 0;
const SWATCH: usize = 10;

fn rows(base: usize, _: usize) -> Vec<Row> {
    let o = options();
    let names = [(Source::Windows, "Couleur d'accent de Windows"), (Source::Cover, "Pochette en cours de lecture"), (Source::Wallpaper, "Fond d'écran"), (Source::Fixed, "Couleur fixe")];
    let mut rows = vec![Row::Section("Teinte des interrupteurs et des jauges".to_string())];
    for (i, (s, name)) in names.iter().enumerate() {
        rows.push(Row::Toggle { id: base + SOURCE + i, glyph: None, text: name.to_string(), on: o.source == *s });
    }
    if o.source == Source::Fixed {
        rows.push(Row::Buttons(
            SWATCHES
                .iter()
                .enumerate()
                .map(|(i, c)| Button {
                    id: base + SWATCH + i,
                    glyph: ' ',
                    primary: o.fixed == *c,
                    colour: Some(D2D1_COLOR_F { r: c[0] as f32 / 255.0, g: c[1] as f32 / 255.0, b: c[2] as f32 / 255.0, a: 1.0 }),
                })
                .collect(),
        ));
    }
    if o.source == Source::Cover && crate::media::current().is_none() {
        rows.push(Row::Note("Rien en lecture : l'accent de Windows en attendant".to_string()));
    }
    rows
}

fn toggle(offset: usize) {
    let mut o = options();
    match offset {
        x if (SOURCE..SOURCE + 4).contains(&x) => {
            o.source = [Source::Windows, Source::Cover, Source::Wallpaper, Source::Fixed][x - SOURCE];
            if o.source == Source::Fixed && o.fixed == [0, 0, 0] {
                o.fixed = SWATCHES[0];
            }
        }
        x if (SWATCH..SWATCH + SWATCHES.len()).contains(&x) => o.fixed = SWATCHES[x - SWATCH],
        _ => return,
    }
    set_options(o);
}

fn command(_: HWND, _: usize) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_round_trip_and_dominate() {
        let (h, s, l) = hsl([255, 0, 0]);
        assert_eq!((h, s, l), (0.0, 1.0, 0.5));
        let (r, g, b) = from_hsl(h, s, l);
        assert!((r - 1.0).abs() < 1e-4 && g.abs() < 1e-4 && b.abs() < 1e-4);
        // Mostly grey with some blue: blue wins.
        let mut px = Vec::new();
        for _ in 0..90 {
            px.extend([128, 128, 128, 255]);
        }
        for _ in 0..10 {
            px.extend([230, 60, 20, 255]);
        }
        let d = dominant(&px);
        assert!(d[2] > d[0], "{d:?}");
    }
}
