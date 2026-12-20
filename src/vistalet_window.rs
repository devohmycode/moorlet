//! The Vistalet themes' window: the themes of `vistalet` as cards. Each shows its chosen
//! wallpaper with a few of its icons over it (arrows go through its wallpapers), its name, what it
//! holds and its size, and its buttons: « Télécharger », which becomes « Appliquer » once the theme
//! is here (icons for the dock, the wallpaper chosen, the look), and « Supprimer » beside it. Two
//! cards come first: the applications' own icons, and a folder of icons of the user's.
//! Drawn with Direct2D into an ordinary window, which the wheel scrolls.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{InvalidateRect, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::vistalet::{self, Step, Theme};

/// Sent to the window when the catalogue changed (from any thread).
const WM_CHANGED: u32 = WM_APP + 0x51;
/// The pointer left the window (asked for with `TrackMouseEvent`).
const WM_MOUSELEAVE: u32 = 0x02A3;

/// Sizes in pixels at 100 %.
const MARGIN: f32 = 24.0;
const GAP: f32 = 16.0;
const HEADER: f32 = 100.0;
const CARD_MIN: f32 = 270.0;
const CARD_H: f32 = 286.0;
const PREVIEW_H: f32 = 150.0;
const BUTTON_H: f32 = 32.0;
const PRIMARY_W: f32 = 132.0;
const DELETE_W: f32 = 100.0;
const ARROW: f32 = 28.0;
const STEP: f32 = 48.0;

/// The cards before the themes: the applications' own icons, then a folder of the user's.
const SPECIAL: usize = 2;

/// The window, while it is open.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// What a click can reach.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    /// A theme's first button (by its place in the catalogue): download, or apply.
    Primary(usize),
    Delete(usize),
    /// A theme's previous or next wallpaper.
    Previous(usize),
    Next(usize),
    Retry,
    /// The applications' own icons in the dock.
    Original,
    /// A folder of the user's own, picked in Windows' folder picker.
    Custom,
}

struct Win {
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    /// The previews made into bitmaps for `target`, by their key in `View::previews`.
    bitmaps: HashMap<String, ID2D1Bitmap>,
    /// The wallpaper shown on each theme's card, by theme.
    chosen: HashMap<String, usize>,
    scroll: f32,
    hover: Option<Target>,
    /// The buttons as last drawn, in window pixels at 100 % (scroll applied).
    targets: Vec<(Target, D2D_RECT_F)>,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
}

/// Tells the window, if open, that the catalogue changed. Any thread.
pub fn changed() {
    let hwnd = WINDOW.load(Ordering::Relaxed);
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CHANGED, WPARAM(0), LPARAM(0));
        }
    }
}

/// Opens the window, or brings it to the front, and reads the catalogue again.
pub fn open() {
    vistalet::load();
    let existing = WINDOW.load(Ordering::Relaxed);
    unsafe {
        if existing != 0 {
            let hwnd = HWND(existing as *mut _);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            return;
        }
        if let Err(e) = create() {
            eprintln!("themes: {e}");
        }
    }
}

unsafe fn create() -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("MoorletThemes");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        // Registered once; a second registration fails harmlessly.
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("Thèmes Vistalet"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        WIN.with(|w| {
            *w.borrow_mut() = Some(Win {
                factory,
                dwrite,
                target: None,
                bitmaps: HashMap::new(),
                chosen: HashMap::new(),
                scroll: 0.0,
                hover: None,
                targets: Vec::new(),
            })
        });

        let dark: i32 = dark().into();
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
        // 980 x 720 at 100 %, in the middle of the screen's work area.
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let (w, h) = ((980.0 * scale) as i32, (720.0 * scale) as i32);
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let (w, h) = (w.min(work.right - work.left), h.min(work.bottom - work.top));
        let _ = SetWindowPos(hwnd, None, work.left + (work.right - work.left - w) / 2, work.top + (work.bottom - work.top - h) / 2, w, h, SWP_NOZORDER);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        Ok(())
    }
}

/// Whether Windows shows applications dark.
fn dark() -> bool {
    let mut value = 1u32;
    let mut size = 4u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    read == ERROR_SUCCESS && value == 0
}

fn rgb(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: ((hex >> 16) & 0xFF) as f32 / 255.0, g: ((hex >> 8) & 0xFF) as f32 / 255.0, b: (hex & 0xFF) as f32 / 255.0, a }
}

struct Palette {
    back: D2D1_COLOR_F,
    card: D2D1_COLOR_F,
    well: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    dim: D2D1_COLOR_F,
    button: D2D1_COLOR_F,
    button_hover: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    on_accent: D2D1_COLOR_F,
    danger: D2D1_COLOR_F,
}

fn palette() -> Palette {
    let accent = crate::panel::accent_colour();
    if dark() {
        Palette {
            back: rgb(0x202020, 1.0),
            card: rgb(0x2C2C2C, 1.0),
            well: rgb(0x242424, 1.0),
            text: rgb(0xFFFFFF, 1.0),
            dim: rgb(0xA8A8A8, 1.0),
            button: rgb(0x3A3A3A, 1.0),
            button_hover: rgb(0x454545, 1.0),
            accent,
            on_accent: rgb(0xFFFFFF, 1.0),
            danger: rgb(0xFF99A4, 1.0),
        }
    } else {
        Palette {
            back: rgb(0xF3F3F3, 1.0),
            card: rgb(0xFFFFFF, 1.0),
            well: rgb(0xEDEDED, 1.0),
            text: rgb(0x1B1B1B, 1.0),
            dim: rgb(0x5F5F5F, 1.0),
            button: rgb(0xEDEDED, 1.0),
            button_hover: rgb(0xE2E2E2, 1.0),
            accent,
            on_accent: rgb(0xFFFFFF, 1.0),
            danger: rgb(0xC42B1C, 1.0),
        }
    }
}

/// The cards' places for a window `width` wide (pixels at 100 %): the number of columns and the
/// card's width.
fn columns(width: f32) -> (usize, f32) {
    let room = (width - 2.0 * MARGIN).max(CARD_MIN);
    let cols = (((room + GAP) / (CARD_MIN + GAP)).floor() as usize).max(1);
    (cols, (room - GAP * (cols - 1) as f32) / cols as f32)
}

/// Card `i`'s rectangle, before scrolling.
fn card_rect(i: usize, width: f32) -> D2D_RECT_F {
    let (cols, card_w) = columns(width);
    let (col, row) = (i % cols, i / cols);
    let left = MARGIN + col as f32 * (card_w + GAP);
    let top = HEADER + row as f32 * (CARD_H + GAP);
    D2D_RECT_F { left, top, right: left + card_w, bottom: top + CARD_H }
}

/// The height of everything, for `count` cards.
fn content_height(count: usize, width: f32) -> f32 {
    let (cols, _) = columns(width);
    let rows = count.div_ceil(cols);
    HEADER + rows as f32 * (CARD_H + GAP) + MARGIN
}

/// "69,4 Mo".
fn megabytes(bytes: u64) -> String {
    format!("{:.1} Mo", bytes as f64 / 1_000_000.0).replace('.', ",")
}

/// "289 icônes · 11 fonds".
fn holds(theme: &Theme) -> String {
    match theme.wallpapers.len() {
        0 => format!("{} icônes", theme.icons),
        1 => format!("{} icônes · 1 fond", theme.icons),
        n => format!("{} icônes · {n} fonds", theme.icons),
    }
}

/// A theme card's first button: its text, and whether it can be clicked. `applied`: the theme is
/// the one in use with the wallpaper shown.
fn primary(step: Option<&Step>, downloaded: bool, applied: bool) -> (String, bool) {
    match step {
        Some(Step::Downloading(Some(share))) => (format!("Téléchargement {} %", (share * 100.0) as u32), false),
        Some(Step::Downloading(None)) => ("Téléchargement…".to_string(), false),
        Some(Step::Extracting) => ("Extraction…".to_string(), false),
        _ if downloaded && applied => ("Appliqué".to_string(), false),
        _ if downloaded => ("Appliquer".to_string(), true),
        _ => ("Télécharger".to_string(), true),
    }
}

/// Of a picture `w` x `h`, the part that fills a frame of `frame_w` x `frame_h` (cropped in the middle).
fn cover(w: f32, h: f32, frame_w: f32, frame_h: f32) -> D2D_RECT_F {
    let scale = (frame_w / w).max(frame_h / h);
    let (sw, sh) = (frame_w / scale, frame_h / scale);
    D2D_RECT_F { left: (w - sw) / 2.0, top: (h - sh) / 2.0, right: (w + sw) / 2.0, bottom: (h + sh) / 2.0 }
}

fn client_size(hwnd: HWND) -> (f32, f32, f32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        ((rc.right - rc.left) as f32 / scale, (rc.bottom - rc.top) as f32 / scale, scale)
    }
}

/// The themes of the catalogue, or none.
fn themes() -> Vec<Theme> {
    match vistalet::view().themes {
        Some(Ok(t)) => t,
        _ => Vec::new(),
    }
}

impl Win {
    fn text_format(&self, size: f32, weight: DWRITE_FONT_WEIGHT, centre: bool) -> Result<IDWriteTextFormat> {
        unsafe {
            let f = self.dwrite.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("fr-fr"))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            if centre {
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
            let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
            f.SetTrimming(&trimming, &sign)?;
            Ok(f)
        }
    }

    /// Segoe Fluent Icons, centred.
    fn glyph_format(&self, size: f32) -> Result<IDWriteTextFormat> {
        unsafe {
            let f = self.dwrite.CreateTextFormat(w!("Segoe Fluent Icons"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
            f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            Ok(f)
        }
    }

    fn render_target(&mut self, hwnd: HWND) -> Result<ID2D1HwndRenderTarget> {
        if let Some(t) = &self.target {
            return Ok(t.clone());
        }
        let mut rc = RECT::default();
        unsafe {
            GetClientRect(hwnd, &mut rc)?;
            let size = D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 };
            let t = self.factory.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES::default(),
                &D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_NONE },
            )?;
            let dpi = GetDpiForWindow(hwnd) as f32;
            t.SetDpi(dpi, dpi);
            self.target = Some(t.clone());
            self.bitmaps.clear();
            Ok(t)
        }
    }

    fn bitmap(&mut self, t: &ID2D1HwndRenderTarget, key: &str, picture: &[u8]) -> Option<ID2D1Bitmap> {
        if let Some(b) = self.bitmaps.get(key) {
            return Some(b.clone());
        }
        let (pixels, w, h) = crate::icons::png_pixels(picture, 1024).ok()?;
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let b = unsafe { t.CreateBitmap(D2D_SIZE_U { width: w as u32, height: h as u32 }, Some(pixels.as_ptr() as *const _), (w * 4) as u32, &props).ok()? };
        self.bitmaps.insert(key.to_string(), b.clone());
        Some(b)
    }

    /// The wallpaper shown on `theme`'s card: the one chosen here, else the one in use, else the first.
    fn chosen(&self, theme: &Theme, applied: Option<&str>) -> usize {
        if let Some(&n) = self.chosen.get(&theme.id) {
            return n.min(theme.wallpapers.len().saturating_sub(1));
        }
        applied.and_then(|name| theme.wallpapers.iter().position(|w| w.name == name)).unwrap_or(0)
    }

    fn paint(&mut self, hwnd: HWND) -> Result<()> {
        let t = self.render_target(hwnd)?;
        let (width, height, _) = client_size(hwnd);
        let p = palette();
        let view = vistalet::view();
        let series = crate::dock_series();
        let (theme_in_use, wallpaper_in_use) = crate::theme_in_use();
        let title = self.text_format(22.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?;
        let name_font = self.text_format(15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?;
        let body = self.text_format(12.5, DWRITE_FONT_WEIGHT_NORMAL, false)?;
        let button_font = self.text_format(13.0, DWRITE_FONT_WEIGHT_NORMAL, true)?;
        let glyph_font = self.glyph_format(56.0)?;
        let arrow_font = self.glyph_format(12.0)?;
        self.targets.clear();
        let scroll = self.scroll;
        let hover = self.hover;

        unsafe {
            t.BeginDraw();
            t.Clear(Some(&p.back));
            let brush = |c: &D2D1_COLOR_F| t.CreateSolidColorBrush(c, None);
            let (text_b, dim_b, card_b, well_b, danger_b) = (brush(&p.text)?, brush(&p.dim)?, brush(&p.card)?, brush(&p.well)?, brush(&p.danger)?);
            let shade_b = brush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.45 })?;
            let white_b = brush(&rgb(0xFFFFFF, 1.0))?;
            let draw_text = |s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, b: &ID2D1SolidColorBrush| {
                let utf16: Vec<u16> = s.encode_utf16().collect();
                t.DrawText(&utf16, f, &r, b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            };

            // The header scrolls with the cards.
            let y0 = -scroll;
            draw_text("Thèmes Vistalet", &title, D2D_RECT_F { left: MARGIN, top: y0 + 16.0, right: width - MARGIN, bottom: y0 + 48.0 }, &text_b);
            let sub = match &view.themes {
                None => "Chargement du catalogue…".to_string(),
                Some(Err(e)) => format!("Catalogue indisponible : {e}"),
                Some(Ok(themes)) => format!("{} thèmes : icônes du dock, fonds d'écran et apparence · téléchargés dans {}", themes.len(), vistalet::themes_dir().display()),
            };
            let sub_b = if matches!(view.themes, Some(Err(_))) { &danger_b } else { &dim_b };
            draw_text(&sub, &body, D2D_RECT_F { left: MARGIN, top: y0 + 50.0, right: width - MARGIN - 130.0, bottom: y0 + 70.0 }, sub_b);
            draw_text(
                "Sous licence CC BY-NC-ND 4.0 · les logos de marque restent la propriété de leurs détenteurs",
                &body,
                D2D_RECT_F { left: MARGIN, top: y0 + 70.0, right: width - MARGIN, bottom: y0 + 88.0 },
                &dim_b,
            );
            if matches!(view.themes, Some(Err(_))) {
                let r = D2D_RECT_F { left: width - MARGIN - 110.0, top: y0 + 44.0, right: width - MARGIN, bottom: y0 + 44.0 + BUTTON_H };
                self.button(&t, &p, &button_font, r, "Réessayer", true, false, hover == Some(Target::Retry))?;
                self.targets.push((Target::Retry, r));
            }

            let themes = match &view.themes {
                Some(Ok(themes)) => themes.clone(),
                _ => Vec::new(),
            };
            let custom = series.as_deref().filter(|s| !themes.iter().any(|th| vistalet::is_series(Some(s), &th.id)));
            for i in 0..SPECIAL + themes.len() {
                let mut r = card_rect(i, width);
                r.top -= scroll;
                r.bottom -= scroll;
                if r.bottom < 0.0 || r.top > height {
                    continue;
                }
                t.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 8.0, radiusY: 8.0 }, &card_b);
                let text_left = r.left + 16.0;
                let text_right = r.right - 16.0;
                let preview = D2D_RECT_F { left: r.left + 10.0, top: r.top + 10.0, right: r.right - 10.0, bottom: r.top + PREVIEW_H };
                let name_r = D2D_RECT_F { left: text_left, top: preview.bottom + 8.0, right: text_right, bottom: preview.bottom + 30.0 };
                let detail_r = D2D_RECT_F { top: name_r.bottom, bottom: name_r.bottom + 20.0, ..name_r };
                let by = r.bottom - 16.0 - BUTTON_H;
                let pr = D2D_RECT_F { left: text_left, top: by, right: (text_left + PRIMARY_W).min(text_right), bottom: by + BUTTON_H };

                if i < SPECIAL {
                    // A large pictogram stands for the preview.
                    t.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: preview, radiusX: 6.0, radiusY: 6.0 }, &well_b);
                    let (glyph, name) = if i == 0 { ('\u{E71D}', "Icônes d'origine") } else { ('\u{E8B7}', "Icônes personnalisées") };
                    draw_text(&glyph.to_string(), &glyph_font, preview, &dim_b);
                    draw_text(name, &name_font, name_r, &text_b);
                    let (detail, label, enabled, target) = if i == 0 {
                        let active = series.is_none();
                        ("Les icônes de chaque application, dans le dock".to_string(), if active { "Appliqué" } else { "Appliquer" }, !active, Target::Original)
                    } else {
                        let detail = match custom {
                            Some(dir) => format!("Dans le dock : {}", crate::dock_icons::series_name(dir)),
                            None => "Un dossier de .ico ou de .png".to_string(),
                        };
                        (detail, "Choisir un dossier…", true, Target::Custom)
                    };
                    draw_text(&detail, &body, detail_r, &dim_b);
                    self.button(&t, &p, &button_font, pr, label, enabled, enabled, hover == Some(target))?;
                    if enabled {
                        self.targets.push((target, pr));
                    }
                    continue;
                }

                let k = i - SPECIAL;
                let theme = &themes[k];
                let in_use = theme_in_use.as_deref() == Some(theme.id.as_str());
                let chosen = self.chosen(theme, if in_use { wallpaper_in_use.as_deref() } else { None });

                // The wallpaper chosen fills the preview; a few icons sit over it.
                t.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: preview, radiusX: 6.0, radiusY: 6.0 }, &well_b);
                let thumb_key = vistalet::thumb_key(&theme.id, chosen);
                if !theme.wallpapers.is_empty()
                    && let Some(picture) = view.previews.get(&thumb_key)
                    && let Some(bitmap) = self.bitmap(&t, &thumb_key, picture)
                {
                    let size = bitmap.GetSize();
                    let source = cover(size.width, size.height, preview.right - preview.left, preview.bottom - preview.top);
                    t.DrawBitmap(&bitmap, Some(&preview), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, Some(&source));
                }
                if let Some(picture) = view.previews.get(&theme.id)
                    && let Some(bitmap) = self.bitmap(&t, &theme.id, picture)
                {
                    let size = bitmap.GetSize();
                    let over = !theme.wallpapers.is_empty();
                    let (room_w, room_h) = (preview.right - preview.left - if over { 72.0 } else { 24.0 }, preview.bottom - preview.top - if over { 40.0 } else { 16.0 });
                    let fit = (room_w / size.width).min(room_h / size.height);
                    let (w, h) = (size.width * fit, size.height * fit);
                    let x = preview.left + (preview.right - preview.left - w) / 2.0;
                    let y = preview.top + (preview.bottom - preview.top - h) / 2.0;
                    t.DrawBitmap(&bitmap, Some(&D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
                // Arrows on the preview's edges go through the wallpapers.
                if theme.wallpapers.len() > 1 {
                    let mid = (preview.top + preview.bottom) / 2.0;
                    for (target, glyph, left) in [(Target::Previous(k), '\u{E76B}', preview.left + 6.0), (Target::Next(k), '\u{E76C}', preview.right - 6.0 - ARROW)] {
                        let a = D2D_RECT_F { left, top: mid - ARROW / 2.0, right: left + ARROW, bottom: mid + ARROW / 2.0 };
                        let shade = if hover == Some(target) { brush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.7 })? } else { shade_b.clone() };
                        t.FillEllipse(&D2D1_ELLIPSE { point: windows_numerics::Vector2 { X: (a.left + a.right) / 2.0, Y: mid }, radiusX: ARROW / 2.0, radiusY: ARROW / 2.0 }, &shade);
                        draw_text(&glyph.to_string(), &arrow_font, a, &white_b);
                        self.targets.push((target, a));
                    }
                }

                draw_text(&theme.name, &name_font, name_r, &text_b);
                let step = view.steps.get(&theme.id);
                let downloaded = vistalet::is_downloaded(&theme.id);
                let wallpaper_name = theme.wallpapers.get(chosen).map(|w| w.name.as_str());
                let applied = downloaded && in_use && (theme.wallpapers.is_empty() || wallpaper_name == wallpaper_in_use.as_deref());
                let detail = match step {
                    Some(Step::Failed(e)) => format!("Échec : {e}"),
                    _ if theme.wallpapers.len() > 1 => {
                        format!("{} · fond {}/{} : {}", holds(theme), chosen + 1, theme.wallpapers.len(), theme.wallpapers[chosen].title)
                    }
                    _ if in_use && downloaded => format!("{} · en cours d'utilisation", holds(theme)),
                    _ if downloaded => format!("{} · téléchargé", holds(theme)),
                    _ => format!("{} · {}", holds(theme), megabytes(theme.size)),
                };
                let detail_b = if matches!(step, Some(Step::Failed(_))) { &danger_b } else { &dim_b };
                draw_text(&detail, &body, detail_r, detail_b);

                let (label, enabled) = primary(step, downloaded, applied);
                self.button(&t, &p, &button_font, pr, &label, enabled, enabled, hover == Some(Target::Primary(k)))?;
                if enabled {
                    self.targets.push((Target::Primary(k), pr));
                }
                let busy = matches!(step, Some(Step::Downloading(_) | Step::Extracting));
                if downloaded && !busy {
                    let dr = D2D_RECT_F { left: pr.right + 8.0, top: by, right: (pr.right + 8.0 + DELETE_W).min(text_right), bottom: by + BUTTON_H };
                    self.button(&t, &p, &button_font, dr, "Supprimer", true, false, hover == Some(Target::Delete(k)))?;
                    self.targets.push((Target::Delete(k), dr));
                }
            }

            // A thin bar on the right shows where the view is.
            let total = content_height(SPECIAL + themes.len(), width);
            if total > height {
                let bar_h = (height * height / total).max(24.0);
                let top = scroll / (total - height) * (height - bar_h);
                let bar = brush(&D2D1_COLOR_F { a: 0.35, ..p.dim })?;
                let r = D2D_RECT_F { left: width - 6.0, top, right: width - 2.0, bottom: top + bar_h };
                t.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 2.0, radiusY: 2.0 }, &bar);
            }

            match t.EndDraw(None, None) {
                Err(e) if e.code() == D2DERR_RECREATE_TARGET => {
                    self.target = None;
                    self.bitmaps.clear();
                    Ok(())
                }
                other => other,
            }
        }
    }

    /// A button: filled with the accent when `strong`, dimmed when not `enabled`.
    #[allow(clippy::too_many_arguments)]
    fn button(&self, t: &ID2D1HwndRenderTarget, p: &Palette, font: &IDWriteTextFormat, r: D2D_RECT_F, label: &str, enabled: bool, strong: bool, hovered: bool) -> Result<()> {
        unsafe {
            let fill = if strong {
                D2D1_COLOR_F { a: if hovered { 0.85 } else { 1.0 }, ..p.accent }
            } else if hovered {
                p.button_hover
            } else {
                p.button
            };
            let ink = if strong { p.on_accent } else { D2D1_COLOR_F { a: if enabled { 1.0 } else { 0.6 }, ..p.text } };
            let fill_b = t.CreateSolidColorBrush(&fill, None)?;
            let ink_b = t.CreateSolidColorBrush(&ink, None)?;
            t.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 5.0, radiusY: 5.0 }, &fill_b);
            let utf16: Vec<u16> = label.encode_utf16().collect();
            let inner = D2D_RECT_F { left: r.left + 6.0, right: r.right - 6.0, ..r };
            t.DrawText(&utf16, font, &inner, &ink_b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
        Ok(())
    }

    fn target_at(&self, x: f32, y: f32) -> Option<Target> {
        self.targets.iter().find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|(t, _)| *t)
    }
}

/// The pointer's place in pixels at 100 %.
fn point(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x / scale, y / scale)
}

fn redraw(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Scrolls by `delta` pixels at 100 %, within the content.
fn scroll_by(hwnd: HWND, delta: f32) {
    let (width, height, _) = client_size(hwnd);
    let count = SPECIAL + themes().len();
    let most = (content_height(count, width) - height).max(0.0);
    WIN.with(|w| {
        if let Some(w) = w.borrow_mut().as_mut() {
            w.scroll = (w.scroll + delta).clamp(0.0, most);
        }
    });
    redraw(hwnd);
}

/// The wallpaper shown on theme `theme`'s card.
fn shown_wallpaper(theme: &Theme) -> usize {
    let (in_use, wallpaper) = crate::theme_in_use();
    let applied = if in_use.as_deref() == Some(theme.id.as_str()) { wallpaper } else { None };
    WIN.with(|w| w.try_borrow().ok().and_then(|w| w.as_ref().map(|w| w.chosen(theme, applied.as_deref())))).unwrap_or(0)
}

/// What a click on `target` does. Runs with no borrow held: it may open a message box.
fn act(hwnd: HWND, target: Target) {
    let themes = themes();
    match target {
        Target::Retry => vistalet::load(),
        Target::Original => crate::set_dock_icons_only(None),
        Target::Custom => crate::choose_dock_series(hwnd),
        Target::Previous(k) | Target::Next(k) => {
            let Some(theme) = themes.get(k) else { return };
            let count = theme.wallpapers.len().max(1);
            let now = shown_wallpaper(theme);
            let next = if matches!(target, Target::Next(_)) { (now + 1) % count } else { (now + count - 1) % count };
            WIN.with(|w| {
                if let Ok(mut w) = w.try_borrow_mut()
                    && let Some(w) = w.as_mut()
                {
                    w.chosen.insert(theme.id.clone(), next);
                }
            });
        }
        Target::Primary(k) => {
            let Some(theme) = themes.get(k) else { return };
            if vistalet::is_downloaded(&theme.id) {
                let chosen = (!theme.wallpapers.is_empty()).then(|| shown_wallpaper(theme));
                if let Err(e) = crate::apply_theme(theme, chosen) {
                    let text = HSTRING::from(format!("Le thème « {} » n'a pas pu être appliqué en entier : {e}", theme.name));
                    unsafe { MessageBoxW(Some(hwnd), &text, w!("Moorlet"), MB_OK | MB_ICONWARNING) };
                }
            } else {
                vistalet::download(theme.clone());
            }
        }
        Target::Delete(k) => {
            let Some(theme) = themes.get(k) else { return };
            let question = HSTRING::from(format!("Supprimer le thème « {} » de ce PC ?", theme.name));
            if unsafe { MessageBoxW(Some(hwnd), &question, w!("Moorlet"), MB_OKCANCEL | MB_ICONQUESTION) } != IDOK {
                return;
            }
            // The dock lets go of the theme's icons before its files go; the wallpaper Windows
            // keeps a copy of stays.
            if vistalet::is_series(crate::dock_series().as_deref(), &theme.id) {
                crate::set_dock_icons_only(None);
            }
            if let Err(e) = vistalet::delete(&theme.id) {
                let text = HSTRING::from(format!("Le thème « {} » n'a pas pu être supprimé : {e}", theme.name));
                unsafe { MessageBoxW(Some(hwnd), &text, w!("Moorlet"), MB_OK | MB_ICONWARNING) };
            }
        }
    }
    redraw(hwnd);
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                WIN.with(|w| {
                    if let Ok(mut w) = w.try_borrow_mut()
                        && let Some(w) = w.as_mut()
                        && let Err(e) = w.paint(hwnd)
                    {
                        eprintln!("themes: {e}");
                    }
                });
                let _ = ValidateRect(Some(hwnd), None);
                LRESULT(0)
            }
            WM_SIZE => {
                let (width, height) = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
                WIN.with(|w| {
                    if let Ok(mut w) = w.try_borrow_mut()
                        && let Some(w) = w.as_mut()
                        && let Some(t) = &w.target
                    {
                        let _ = t.Resize(&D2D_SIZE_U { width: width.max(1), height: height.max(1) });
                    }
                });
                scroll_by(hwnd, 0.0);
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lparam.0 as *const RECT);
                WIN.with(|w| {
                    if let Ok(mut w) = w.try_borrow_mut()
                        && let Some(w) = w.as_mut()
                    {
                        w.target = None;
                    }
                });
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                info.ptMinTrackSize = POINT { x: ((CARD_MIN + 2.0 * MARGIN + 40.0) * scale) as i32, y: (400.0 * scale) as i32 };
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                scroll_by(hwnd, -delta * STEP * 2.0);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                match wparam.0 as u32 {
                    0x1B => {
                        let _ = DestroyWindow(hwnd);
                    }
                    0x21 => scroll_by(hwnd, -client_size(hwnd).1 * 0.9),
                    0x22 => scroll_by(hwnd, client_size(hwnd).1 * 0.9),
                    0x26 => scroll_by(hwnd, -STEP),
                    0x28 => scroll_by(hwnd, STEP),
                    0x24 => scroll_by(hwnd, -f32::MAX / 2.0),
                    0x23 => scroll_by(hwnd, f32::MAX / 2.0),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = point(hwnd, lparam);
                let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut track);
                let changed = WIN.with(|w| {
                    let Ok(mut w) = w.try_borrow_mut() else { return false };
                    let Some(w) = w.as_mut() else { return false };
                    let now = w.target_at(x, y);
                    let changed = now != w.hover;
                    w.hover = now;
                    changed
                });
                if changed {
                    redraw(hwnd);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                WIN.with(|w| {
                    if let Ok(mut w) = w.try_borrow_mut()
                        && let Some(w) = w.as_mut()
                    {
                        w.hover = None;
                    }
                });
                redraw(hwnd);
                LRESULT(0)
            }
            WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
                let on_button = WIN.with(|w| w.try_borrow().ok().and_then(|w| w.as_ref().map(|w| w.hover.is_some())).unwrap_or(false));
                let _ = SetCursor(LoadCursorW(None, if on_button { IDC_HAND } else { IDC_ARROW }).ok());
                LRESULT(1)
            }
            WM_LBUTTONUP => {
                let (x, y) = point(hwnd, lparam);
                let target = WIN.with(|w| w.try_borrow().ok().and_then(|w| w.as_ref().and_then(|w| w.target_at(x, y))));
                if let Some(target) = target {
                    act(hwnd, target);
                }
                LRESULT(0)
            }
            WM_CHANGED => {
                redraw(hwnd);
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                let dark: i32 = dark().into();
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
                redraw(hwnd);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DESTROY => {
                WINDOW.store(0, Ordering::Relaxed);
                WIN.with(|w| {
                    if let Ok(mut w) = w.try_borrow_mut() {
                        *w = None;
                    }
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_button_follows_the_theme() {
        assert_eq!(primary(None, false, false), ("Télécharger".to_string(), true));
        assert_eq!(primary(Some(&Step::Downloading(Some(0.42))), false, false), ("Téléchargement 42 %".to_string(), false));
        assert_eq!(primary(Some(&Step::Extracting), false, false), ("Extraction…".to_string(), false));
        assert_eq!(primary(None, true, false), ("Appliquer".to_string(), true));
        assert_eq!(primary(None, true, true), ("Appliqué".to_string(), false));
        // A failure leaves the theme as it was: downloaded or not.
        assert_eq!(primary(Some(&Step::Failed("x".into())), false, false), ("Télécharger".to_string(), true));
    }

    #[test]
    fn cards_fill_the_width() {
        assert_eq!(columns(980.0).0, 3);
        assert_eq!(columns(300.0).0, 1);
        let r = card_rect(4, 980.0);
        assert_eq!((r.top, r.left), (HEADER + CARD_H + GAP, MARGIN + columns(980.0).1 + GAP));
    }

    #[test]
    fn a_picture_fills_its_frame_cropped_in_the_middle() {
        // A 16:9 picture in a 2:1 frame loses some of its height.
        let r = cover(1600.0, 900.0, 200.0, 100.0);
        assert_eq!((r.left, r.right), (0.0, 1600.0));
        assert_eq!((r.top, r.bottom), (50.0, 850.0));
    }

    #[test]
    fn says_what_a_theme_holds() {
        let theme = |walls: usize| Theme {
            id: "x".into(),
            name: "X".into(),
            icons: 289,
            wallpapers: (0..walls)
                .map(|_| vistalet::Wallpaper { name: String::new(), title: String::new(), files: Vec::new(), thumb: String::new() })
                .collect(),
            look: None,
            size: 0,
            sha256: String::new(),
            url: String::new(),
            preview: String::new(),
        };
        assert_eq!(holds(&theme(0)), "289 icônes");
        assert_eq!(holds(&theme(1)), "289 icônes · 1 fond");
        assert_eq!(holds(&theme(11)), "289 icônes · 11 fonds");
        assert_eq!(megabytes(69_400_000), "69,4 Mo");
    }
}
