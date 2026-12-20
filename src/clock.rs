//! The dock's clock: a dial with hands that show the time, moving. The dial is the series' own
//! (`ClockFace.png` in a theme, with the hands' place and colours in its `vistalet.json`), else
//! one Moorlet draws. The hands are vector shapes over the icon, turned by looping animations
//! the compositor runs by itself; Moorlet only sets them on the time now and then.

use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Foundation::TimeSpan;
use windows::UI::Color;
use windows::UI::Composition::{
    AnimationIterationBehavior, CompositionObject, CompositionSpriteShape, CompositionStretch, CompositionStrokeCap, Compositor, ShapeVisual, SpriteVisual,
};
use windows::core::{HSTRING, Interface, Result};
use windows_numerics::Vector2;

/// The dock item that stands for the clock (not a program's path).
pub const ITEM: &str = "moorlet:clock";
/// Its name under the pointer, and what a click opens.
pub const NAME: &str = "Horloge";
pub const OPENS: &str = "ms-clock:";

/// How the hands sit on the dial, in fractions of the icon's side, and their colours.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    /// The dial's picture, when the series has one.
    pub face: Option<PathBuf>,
    pub centre: (f32, f32),
    /// The longest hand's reach.
    pub radius: f32,
    pub hands: Color,
    pub second: Color,
    /// The hour hand's width, in fractions of `radius`.
    pub width: f32,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            face: None,
            centre: (0.5, 0.5),
            radius: 0.38,
            hands: Color { A: 255, R: 0x2A, G: 0x2A, B: 0x2E },
            second: Color { A: 255, R: 0xE8, G: 0x50, B: 0x3A },
            width: 0.12,
        }
    }
}

/// `#RRGGBB` or `#AARRGGBB`.
fn colour(text: &str) -> Option<Color> {
    let hex = text.strip_prefix('#')?;
    let v = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some(Color { A: 255, R: (v >> 16) as u8, G: (v >> 8) as u8, B: v as u8 }),
        8 => Some(Color { A: (v >> 24) as u8, R: (v >> 16) as u8, G: (v >> 8) as u8, B: v as u8 }),
        _ => None,
    }
}

/// The clock of series `dir`: the `clock` entry of its `vistalet.json` and its dial picture, or
/// Moorlet's own.
pub fn style(dir: Option<&Path>) -> Style {
    let Some(dir) = dir else { return Style::default() };
    let entry = std::fs::read(dir.join("vistalet.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("clock").cloned());
    let Some(entry) = entry else { return Style::default() };
    parse(&entry, |name| crate::dock_icons::file(dir, name))
}

/// A `clock` entry read, its dial found by `find` from its name.
fn parse(entry: &serde_json::Value, find: impl Fn(&str) -> Option<PathBuf>) -> Style {
    let d = Style::default();
    let num = |key: &str| entry.get(key).and_then(|v| v.as_f64()).map(|v| v as f32);
    let pair = entry.get("centre").and_then(|v| v.as_array()).and_then(|a| Some((a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32)));
    let face = entry.get("face").and_then(|v| v.as_str()).and_then(find);
    Style {
        // Without its own dial, the hands go on Moorlet's: where they belong there.
        centre: if face.is_some() { pair.unwrap_or(d.centre) } else { d.centre },
        radius: if face.is_some() { num("radius").unwrap_or(d.radius).clamp(0.05, 0.5) } else { d.radius },
        hands: entry.get("hands").and_then(|v| v.as_str()).and_then(colour).unwrap_or(d.hands),
        second: entry.get("second").and_then(|v| v.as_str()).and_then(colour).unwrap_or(d.second),
        width: num("width").unwrap_or(d.width).clamp(0.03, 0.3),
        face,
    }
}

/// Moorlet's dial, `px` pixels square, as premultiplied BGRA: a light disc, a thin rim and, for
/// the hands (`marks`), the hours' marks.
pub fn drawn_face(px: i32, marks: bool) -> (Vec<u8>, i32, i32) {
    let n = px.max(8) as f32;
    let (c, r) = (n / 2.0, n * 0.46);
    let mut pixels = vec![0u8; (px * px * 4) as usize];
    // The hours' marks: from 0.80 to 0.92 of the radius (the quarters a little longer and wider).
    let marks: Vec<(f32, f32, f32, f32, f32)> = (0..if marks { 12 } else { 0 })
        .map(|h| {
            let a = h as f32 * std::f32::consts::TAU / 12.0;
            let (s, co) = a.sin_cos();
            let (inner, w) = if h % 3 == 0 { (0.76, n * 0.035) } else { (0.82, n * 0.022) };
            (c + s * r * inner, c - co * r * inner, c + s * r * 0.9, c - co * r * 0.9, w)
        })
        .collect();
    for y in 0..px {
        for x in 0..px {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = ((fx - c).powi(2) + (fy - c).powi(2)).sqrt();
            let disc = (r - d + 0.5).clamp(0.0, 1.0);
            if disc <= 0.0 {
                continue;
            }
            // Light at the top, a little darker below.
            let t = (fy / n).clamp(0.0, 1.0);
            let mut rgb = [0.97 - 0.07 * t, 0.97 - 0.07 * t, 0.96 - 0.07 * t];
            // The rim.
            let rim = ((n * 0.03) - (r - d) + 0.5).clamp(0.0, 1.0);
            let ink = [0.62, 0.62, 0.64];
            for (v, i) in rgb.iter_mut().zip(ink) {
                *v = *v * (1.0 - rim) + i * rim;
            }
            for &(x1, y1, x2, y2, w) in &marks {
                let cover = (w / 2.0 - segment_distance(fx, fy, x1, y1, x2, y2) + 0.5).clamp(0.0, 1.0);
                for v in rgb.iter_mut() {
                    *v = *v * (1.0 - cover) + 0.25 * cover;
                }
            }
            let i = ((y * px + x) * 4) as usize;
            pixels[i] = (rgb[2] * disc * 255.0) as u8;
            pixels[i + 1] = (rgb[1] * disc * 255.0) as u8;
            pixels[i + 2] = (rgb[0] * disc * 255.0) as u8;
            pixels[i + 3] = (disc * 255.0) as u8;
        }
    }
    (pixels, px, px)
}

/// How far point (`x`, `y`) is from the segment (`x1`, `y1`)–(`x2`, `y2`).
fn segment_distance(x: f32, y: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let t = (((x - x1) * dx + (y - y1) * dy) / (dx * dx + dy * dy).max(f32::EPSILON)).clamp(0.0, 1.0);
    ((x - x1 - t * dx).powi(2) + (y - y1 - t * dy).powi(2)).sqrt()
}

/// The hands on an icon, to set on the time again.
pub struct Hands {
    hour: CompositionSpriteShape,
    minute: CompositionSpriteShape,
    second: CompositionSpriteShape,
    /// When they were last set on the time.
    pub set_at: std::time::SystemTime,
}

/// The icon's side in the hands' own measure: the shapes are drawn in a 100 × 100 box that
/// follows the icon's size as the dock's wave changes it.
const BOX: f32 = 100.0;

/// Puts the hands of `style` over `icon` and sets them going.
pub fn attach(compositor: &Compositor, icon: &SpriteVisual, style: &Style) -> Result<Hands> {
    let visual: ShapeVisual = compositor.CreateShapeVisual()?;
    visual.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
    let view = compositor.CreateViewBox()?;
    view.SetSize(Vector2 { X: BOX, Y: BOX })?;
    view.SetStretch(CompositionStretch::Uniform)?;
    visual.SetViewBox(&view)?;
    let centre = Vector2 { X: style.centre.0 * BOX, Y: style.centre.1 * BOX };
    let r = style.radius * BOX;
    // A hand pointing up from the centre (`tail` past it the other way), turned about the centre.
    let hand = |length: f32, tail: f32, width: f32, colour: Color| -> Result<CompositionSpriteShape> {
        let line = compositor.CreateLineGeometry()?;
        line.SetStart(Vector2 { X: centre.X, Y: centre.Y + tail })?;
        line.SetEnd(Vector2 { X: centre.X, Y: centre.Y - length })?;
        let shape = compositor.CreateSpriteShapeWithGeometry(&line)?;
        shape.SetStrokeBrush(&compositor.CreateColorBrushWithColor(colour)?)?;
        shape.SetStrokeThickness(width)?;
        shape.SetStrokeStartCap(CompositionStrokeCap::Round)?;
        shape.SetStrokeEndCap(CompositionStrokeCap::Round)?;
        shape.SetCenterPoint(centre)?;
        visual.Shapes()?.Append(&shape)?;
        Ok(shape)
    };
    let w = style.width * r;
    let hour = hand(r * 0.55, 0.0, w, style.hands)?;
    let minute = hand(r * 0.85, 0.0, w * 0.75, style.hands)?;
    let second = hand(r * 0.92, r * 0.18, (w * 0.3).max(0.8), style.second)?;
    // The pin at the centre, over the hands.
    let pin = compositor.CreateEllipseGeometry()?;
    pin.SetCenter(centre)?;
    let pr = (w * 0.55).max(1.2);
    pin.SetRadius(Vector2 { X: pr, Y: pr })?;
    let pin_shape = compositor.CreateSpriteShapeWithGeometry(&pin)?;
    pin_shape.SetFillBrush(&compositor.CreateColorBrushWithColor(style.second)?)?;
    visual.Shapes()?.Append(&pin_shape)?;
    icon.Children()?.InsertAtTop(&visual)?;
    let mut hands = Hands { hour, minute, second, set_at: std::time::UNIX_EPOCH };
    hands.set(compositor)?;
    Ok(hands)
}

/// The hands' angles now, in degrees from twelve o'clock: hours, minutes, seconds (each moving
/// on smoothly between its marks).
fn angles() -> (f32, f32, f32) {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    angles_at(t.wHour as u32, t.wMinute as u32, t.wSecond as u32, t.wMilliseconds as u32)
}

fn angles_at(hour: u32, minute: u32, second: u32, millis: u32) -> (f32, f32, f32) {
    let s = second as f32 + millis as f32 / 1000.0;
    let m = minute as f32 + s / 60.0;
    let h = (hour % 12) as f32 + m / 60.0;
    (h * 30.0, m * 6.0, s * 6.0)
}

impl Hands {
    /// Sets the hands on the time now and lets them turn: a turn a minute, an hour, twelve hours.
    pub fn set(&mut self, compositor: &Compositor) -> Result<()> {
        let (h, m, s) = angles();
        let easing = compositor.CreateLinearEasingFunction()?;
        for (shape, from, period) in [(&self.hour, h, 12 * 3600), (&self.minute, m, 3600), (&self.second, s, 60)] {
            let turn = compositor.CreateScalarKeyFrameAnimation()?;
            turn.InsertKeyFrameWithEasingFunction(0.0, from, &easing)?;
            turn.InsertKeyFrameWithEasingFunction(1.0, from + 360.0, &easing)?;
            turn.SetDuration(TimeSpan::from(Duration::from_secs(period)))?;
            turn.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
            let object: CompositionObject = shape.cast()?;
            object.StartAnimation(&HSTRING::from("RotationAngleInDegrees"), &turn)?;
        }
        self.set_at = std::time::SystemTime::now();
        Ok(())
    }

    /// Whether the hands should be set on the time again: a while has passed, or the clock of
    /// the system moved (a sleep, a change of time).
    pub fn due(&self) -> bool {
        std::time::SystemTime::now().duration_since(self.set_at).map_or(true, |d| d > Duration::from_secs(300))
    }
}

/// The time as the digital clock shows it: "09:41".
fn time_text() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

/// The digital clock: the time in figures over the dial, in its hands' colour.
pub struct Digits {
    visual: SpriteVisual,
    colour: Color,
    /// What it shows now: drawn again only when the minute changes.
    shown: String,
}

/// How large the figures are drawn: sharp at the dock's largest, the visual scales them down.
const FIGURES: f32 = 96.0;

/// Puts the time in figures over `icon`, inside the dial of `style`.
pub fn attach_digits(compositor: &Compositor, painter: &crate::icons::IconPainter, icon: &SpriteVisual, style: &Style) -> Result<Digits> {
    let visual = compositor.CreateSpriteVisual()?;
    // The box inside the dial: a little narrower than it, a little more than half as tall.
    let (cx, cy, r) = (style.centre.0, style.centre.1, style.radius / 0.92);
    visual.SetRelativeOffsetAdjustment(windows_numerics::Vector3 { X: cx - r * 0.8, Y: cy - r * 0.45, Z: 0.0 })?;
    visual.SetRelativeSizeAdjustment(Vector2 { X: r * 1.6, Y: r * 0.9 })?;
    icon.Children()?.InsertAtTop(&visual)?;
    let mut digits = Digits { visual, colour: style.hands, shown: String::new() };
    digits.update(compositor, painter)?;
    Ok(digits)
}

impl Digits {
    /// Draws the time again when the minute has changed.
    pub fn update(&mut self, compositor: &Compositor, painter: &crate::icons::IconPainter) -> Result<()> {
        let text = time_text();
        if text == self.shown {
            return Ok(());
        }
        let c = self.colour;
        let ink = windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F { r: c.R as f32 / 255.0, g: c.G as f32 / 255.0, b: c.B as f32 / 255.0, a: c.A as f32 / 255.0 };
        let label = painter.label(&text, FIGURES, ink)?;
        let brush = compositor.CreateSurfaceBrushWithSurface(&label.surface)?;
        brush.SetStretch(CompositionStretch::Uniform)?;
        self.visual.SetBrush(&brush)?;
        self.shown = text;
        Ok(())
    }
}

/// The dock's clock, with hands or in figures.
pub enum Clock {
    Hands(Hands),
    Digits(Digits),
}

impl Clock {
    /// Every second: the hands set on the time again now and then, the figures each minute.
    /// `now` sets the hands at once (the system's time changed).
    pub fn tick(&mut self, compositor: &Compositor, painter: &crate::icons::IconPainter, now: bool) {
        let result = match self {
            Clock::Hands(hands) if now || hands.due() => hands.set(compositor),
            Clock::Hands(_) => Ok(()),
            Clock::Digits(digits) => digits.update(compositor, painter),
        };
        if let Err(e) = result {
            eprintln!("clock: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_the_hands_with_the_time() {
        assert_eq!(angles_at(0, 0, 0, 0), (0.0, 0.0, 0.0));
        assert_eq!(angles_at(15, 0, 0, 0), (90.0, 0.0, 0.0));
        let (h, m, s) = angles_at(10, 30, 15, 500);
        // 10:30:15.5 — the minute hand a quarter of a minute past 30, the hour hand past half ten.
        assert!((h - 315.129).abs() < 0.01 && (m - 181.55).abs() < 0.01 && (s - 93.0).abs() < 0.01, "{h} {m} {s}");
    }

    #[test]
    fn reads_a_theme_clock() {
        let entry = serde_json::json!({ "face": "ClockFace", "centre": [0.5, 0.56], "radius": 0.3, "hands": "#FFFFFF", "second": "#80FF0000" });
        let style = parse(&entry, |name| Some(PathBuf::from(format!("{name}.png"))));
        assert_eq!(style.face, Some(PathBuf::from("ClockFace.png")));
        assert_eq!(style.centre, (0.5, 0.56));
        assert_eq!(style.hands, Color { A: 255, R: 255, G: 255, B: 255 });
        assert_eq!(style.second, Color { A: 0x80, R: 255, G: 0, B: 0 });
        // Without its dial, the hands stay where Moorlet's dial has them.
        let style = parse(&entry, |_| None);
        assert_eq!((style.face, style.centre, style.radius), (None, (0.5, 0.5), 0.38));
    }

    #[test]
    fn draws_a_round_dial() {
        let (pixels, w, h) = drawn_face(64, true);
        assert_eq!((w, h, pixels.len()), (64, 64, 64 * 64 * 4));
        // Clear at the corner, opaque at the centre.
        assert_eq!(pixels[3], 0);
        assert_eq!(pixels[((32 * 64 + 32) * 4 + 3) as usize], 255);
    }
}
