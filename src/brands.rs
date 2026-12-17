//! The AI services' marks (Claude, Codex, Cursor…), drawn from a small font of their own,
//! `assets/brand-marks.ttf` (see `assets/NOTICE`), loaded from memory.
//!
//! A mark is a character between U+F000 and U+F0FF; any text laid out with `apply` draws those
//! characters from that font, the rest from its own.

use std::cell::RefCell;

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::*;

const FONT: &[u8] = include_bytes!("../assets/brand-marks.ttf");

pub const CLAUDE: char = '\u{F001}';
pub const CODEX: char = '\u{F002}';
pub const ANTIGRAVITY: char = '\u{F003}';
pub const OPENCODE: char = '\u{F004}';
pub const CURSOR: char = '\u{F005}';
pub const GROK: char = '\u{F006}';
pub const DROID: char = '\u{F007}';
pub const COPILOT: char = '\u{F008}';
pub const AMP: char = '\u{F009}';
pub const WARP: char = '\u{F00A}';
/// Antigravity's mark for its Claude and GPT models: the font has no glyph of its own for it,
/// `glyphs` draws Antigravity's in its place; only its colour differs (amber, as in Trayglow).
pub const ANTIGRAVITY_CLAUDE: char = '\u{F0F3}';

/// The marks of the services' profiles: each borrows its service's glyph (`set_aliases`).
static ALIASES: std::sync::Mutex<Vec<(char, char)>> = std::sync::Mutex::new(Vec::new());

/// The `n`-th profile's mark: a character of its own, drawn with its service's glyph.
pub fn profile_mark(n: usize) -> char {
    char::from_u32(0xF0B0 + (n as u32 % 64)).unwrap_or(CLAUDE)
}

/// Sets the profiles' marks: each with the service mark whose glyph it borrows.
pub fn set_aliases(aliases: Vec<(char, char)>) {
    if let Ok(mut a) = ALIASES.lock() {
        *a = aliases;
    }
}

/// The mark whose glyph `mark` is drawn with: its own, or the one it borrows.
fn base(mark: char) -> char {
    if mark == ANTIGRAVITY_CLAUDE {
        return ANTIGRAVITY;
    }
    ALIASES.lock().ok().and_then(|a| a.iter().find(|(alias, _)| *alias == mark).map(|(_, base)| *base)).unwrap_or(mark)
}

/// `text` as the font draws it: a mark that borrows another's glyph takes that one.
pub fn glyphs(text: &str) -> Vec<u16> {
    text.chars()
        .map(|c| if ('\u{F000}'..='\u{F0FF}').contains(&c) { base(c) } else { c })
        .collect::<String>()
        .encode_utf16()
        .collect()
}

fn is_mark(unit: u16) -> bool {
    (0xF000..=0xF0FF).contains(&unit)
}

thread_local! {
    /// The font's collection and family name, made once (None if it could not be).
    static MARKS: RefCell<Option<Option<(IDWriteFontCollection1, HSTRING)>>> = const { RefCell::new(None) };
}

fn load(dwrite: &IDWriteFactory) -> Result<(IDWriteFontCollection1, HSTRING)> {
    unsafe {
        let factory: IDWriteFactory5 = dwrite.cast()?;
        let loader = factory.CreateInMemoryFontFileLoader()?;
        factory.RegisterFontFileLoader(&loader)?;
        // No owner: the loader keeps its own copy of the bytes.
        let file = loader.CreateInMemoryFontFileReference(&factory, FONT.as_ptr() as *const _, FONT.len() as u32, None)?;
        let builder = factory.CreateFontSetBuilder()?;
        builder.AddFontFile(&file)?;
        let collection = factory.CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?;
        let names = collection.GetFontFamily(0)?.GetFamilyNames()?;
        let mut name = [0u16; 128];
        names.GetString(0, &mut name)?;
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        Ok((collection, HSTRING::from_wide(&name[..end])))
    }
}

/// Colours the user chose for some marks (0xRRGGBB), on any background.
static CHOSEN: std::sync::Mutex<Vec<(char, u32)>> = std::sync::Mutex::new(Vec::new());

/// Sets the colours the user chose, by mark.
pub fn set_chosen(chosen: Vec<(char, u32)>) {
    if let Ok(mut c) = CHOSEN.lock() {
        *c = chosen;
    }
}

/// A colour from 0xRRGGBB.
pub fn rgb(value: u32) -> D2D1_COLOR_F {
    let part = |shift: u32| ((value >> shift) & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r: part(16), g: part(8), b: part(0), a: 1.0 }
}

/// A mark's colour: the one the user chose, else its brand's (`brand`). None for a character that
/// is not a mark.
pub fn colour(mark: char, on_dark: bool) -> Option<D2D1_COLOR_F> {
    if let Some(&(_, value)) = CHOSEN.lock().ok()?.iter().find(|(m, _)| *m == mark) {
        return Some(rgb(value));
    }
    brand(mark, on_dark).map(rgb)
}

/// A mark's brand colour (0xRRGGBB), as Trayglow shows it: a light shade on a dark background
/// (`on_dark`), a deep one on a light background.
pub fn brand(mark: char, on_dark: bool) -> Option<u32> {
    // A profile shows its service's colour until one is chosen for it.
    let mark = if mark == ANTIGRAVITY_CLAUDE { mark } else { base(mark) };
    let (light, deep) = match mark {
        CLAUDE => (0xF09A7A, 0xA94F32),
        CODEX => (0x93C5FD, 0x1D4ED8),
        ANTIGRAVITY => (0x5EEAD4, 0x007A6C),
        ANTIGRAVITY_CLAUDE => (0xFCD34D, 0xB45309),
        OPENCODE => (0x81C784, 0x1B5E20),
        CURSOR => (0xF1F5F9, 0x1A1A1A),
        GROK => (0xC4B5FD, 0x6D28D9),
        DROID => (0xFB923C, 0x7C2D12),
        COPILOT => (0xF9A8D4, 0x9D174D),
        AMP => (0xFDA4AF, 0xBE123C),
        WARP => (0x7DD3FC, 0x0369A1),
        _ => return None,
    };
    Some(if on_dark { light } else { deep })
}

/// Paints the marks in `text` (the layout's own text, in UTF-16) in their brand colours, the rest
/// keeping the brush it is drawn with.
pub fn paint(dc: &ID2D1DeviceContext, layout: &IDWriteTextLayout, text: &[u16], on_dark: bool) {
    for (at, &unit) in text.iter().enumerate() {
        let Some(colour) = char::from_u32(unit as u32).and_then(|c| colour(c, on_dark)) else { continue };
        let range = DWRITE_TEXT_RANGE { startPosition: at as u32, length: 1 };
        unsafe {
            if let Ok(brush) = dc.CreateSolidColorBrush(&colour, None) {
                let _ = layout.SetDrawingEffect(&brush, range);
            }
        }
    }
}

/// Draws the marks in `text` (the layout's own text, in UTF-16) from the marks' font.
pub fn apply(dwrite: &IDWriteFactory, layout: &IDWriteTextLayout, text: &[u16]) {
    if !text.iter().any(|&u| is_mark(u)) {
        return;
    }
    MARKS.with(|marks| {
        let mut marks = marks.borrow_mut();
        let Some((collection, family)) = marks.get_or_insert_with(|| load(dwrite).ok()) else { return };
        for (at, &unit) in text.iter().enumerate() {
            if is_mark(unit) {
                let range = DWRITE_TEXT_RANGE { startPosition: at as u32, length: 1 };
                unsafe {
                    let _ = layout.SetFontCollection(&*collection, range);
                    let _ = layout.SetFontFamilyName(&*family, range);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The font loads from memory and draws every mark used.
    #[test]
    fn every_mark_is_in_the_font() {
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap() };
        let (collection, family) = load(&dwrite).expect("the marks' font");
        eprintln!("family: {family}");
        let font = unsafe { collection.GetFontFamily(0).unwrap().GetFont(0).unwrap() };
        for mark in [CLAUDE, CODEX, ANTIGRAVITY, OPENCODE, CURSOR, GROK, DROID, COPILOT, AMP, WARP] {
            assert!(unsafe { font.HasCharacter(mark as u32) }.as_bool(), "no glyph for {:X}", mark as u32);
        }
    }
}
