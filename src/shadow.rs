//! The drop shadow under a glass plate.
//!
//! The shadow lives in its own window, larger than the plate and set just behind it:
//! - the window is layered and transparent to the mouse, so its margin never blocks clicks;
//! - its region leaves out the plate's own area, so no shadow lies under the glass
//!   (the HostBackdropBrush would otherwise blur the shadow into the plate and darken it);
//! - a SpriteVisual casts a composition DropShadow whose mask is a rounded rectangle,
//!   rendered off-tree through a CompositionVisualSurface.

use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionObject, CompositionRoundedRectangleGeometry, CompositionVisualSurface, Compositor, ContainerVisual, ExpressionAnimation, ShapeVisual,
    SpriteVisual,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::{Vector2, Vector3};

pub const CLASS: PCWSTR = w!("MoorletShadow");

pub struct Shadow {
    pub hwnd: HWND,
    /// How far the shadow window extends past the plate on each side, in pixels.
    pub margin: i32,
    _target: DesktopWindowTarget,
    /// The window's root: fading it fades the whole shadow.
    pub root: ContainerVisual,
    caster: SpriteVisual,
    mask_geometry: CompositionRoundedRectangleGeometry,
    mask_visual: ShapeVisual,
    mask_surface: CompositionVisualSurface,
}

pub fn register_class() -> Result<()> {
    unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(shadow_wndproc),
            hInstance: GetModuleHandleW(None)?.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_thread());
        }
    }
    Ok(())
}

extern "system" fn shadow_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Creates the shadow window for a plate at (`x`, `y`), `w` x `h` pixels, with corners of `radius`.
/// `strength` scales the blur, drop and darkness (1.0 for the bar and dock, less for small plates).
#[allow(clippy::too_many_arguments)]
pub fn create(compositor: &Compositor, x: i32, y: i32, w: i32, h: i32, radius: f32, scale: f32, strength: f32, visible: bool) -> Result<Shadow> {
    let blur = 30.0 * scale * strength;
    let drop = 10.0 * scale * strength;
    let margin = (blur + drop).ceil() as i32 + 4;
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!(""),
            WS_POPUP,
            x - margin,
            y - margin,
            w + 2 * margin,
            h + 2 * margin,
            None,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?;
        // A layered window is drawn only once it has its attributes.
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;

        let interop: ICompositorDesktopInterop = compositor.cast()?;
        let target = interop.CreateDesktopWindowTarget(hwnd, false)?;
        let root = compositor.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;

        // The mask: an opaque rounded rectangle the size of the plate, rendered off-tree.
        let mask_geometry = compositor.CreateRoundedRectangleGeometry()?;
        let shape = compositor.CreateSpriteShapeWithGeometry(&mask_geometry)?;
        shape.SetFillBrush(&compositor.CreateColorBrushWithColor(Color { A: 255, R: 0, G: 0, B: 0 })?)?;
        let mask_visual = compositor.CreateShapeVisual()?;
        mask_visual.Shapes()?.Append(&shape)?;
        let mask_surface = compositor.CreateVisualSurface()?;
        mask_surface.SetSourceVisual(&mask_visual)?;
        let mask = compositor.CreateSurfaceBrushWithSurface(&mask_surface)?;

        let drop_shadow = compositor.CreateDropShadow()?;
        drop_shadow.SetBlurRadius(blur)?;
        drop_shadow.SetOffset(Vector3 { X: 0.0, Y: drop, Z: 0.0 })?;
        drop_shadow.SetColor(Color { A: 255, R: 0, G: 0, B: 0 })?;
        drop_shadow.SetOpacity(0.45 * strength.sqrt())?;
        drop_shadow.SetMask(&mask)?;

        // The caster has no brush of its own: only its shadow is drawn.
        let caster = compositor.CreateSpriteVisual()?;
        caster.SetOffset(Vector3 { X: margin as f32, Y: margin as f32, Z: 0.0 })?;
        caster.SetShadow(&drop_shadow)?;
        root.Children()?.InsertAtTop(&caster)?;

        let shadow = Shadow { hwnd, margin, _target: target, root, caster, mask_geometry, mask_visual, mask_surface };
        shadow.place(x, y, w, h, radius, visible)?;
        Ok(shadow)
    }
}

impl Shadow {
    /// For a plate that moves and grows inside its window (the dock's): the shadow window covers
    /// that window (`window`, on screen), with a hole the size of the plate at rest (`rest`, in
    /// window pixels), and the shadow is cast where the plate now is (`plate`). The window stays
    /// put while the plate moves: `follow` moves the shadow with it.
    pub fn place_around(&self, window: (i32, i32, i32, i32), rest: (f32, f32, f32, f32), plate: (f32, f32, f32, f32), radius: f32, visible: bool) -> Result<()> {
        let m = self.margin;
        let (x, y, w, h) = window;
        let (sw, sh) = (w + 2 * m, h + 2 * m);
        self.follow(plate, radius, None)?;
        unsafe {
            let all = CreateRectRgn(0, 0, sw, sh);
            let d = (radius * 2.0) as i32;
            let (rx, ry, rw, rh) = (rest.0.round() as i32, rest.1.round() as i32, rest.2.round() as i32, rest.3.round() as i32);
            let hole = CreateRoundRectRgn(m + rx + 1, m + ry + 1, m + rx + rw, m + ry + rh, d, d);
            CombineRgn(Some(all), Some(all), Some(hole), RGN_DIFF);
            let _ = DeleteObject(hole.into());
            SetWindowRgn(self.hwnd, Some(all), false); // the window now owns the region
            let show = if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x - m, y - m, sw, sh, SWP_NOACTIVATE | show)?;
        }
        Ok(())
    }

    /// Binds the shadow to a plate whose place and size the compositor works out: `offset` gives
    /// the caster's place in this window (the margin included), `size` the plate's size.
    pub fn bind(&self, offset: &ExpressionAnimation, size: &ExpressionAnimation) -> Result<()> {
        let start = |object: CompositionObject, property: &str, animation: &ExpressionAnimation| object.StartAnimation(&HSTRING::from(property), animation);
        start(self.caster.cast()?, "Offset", offset)?;
        start(self.caster.cast()?, "Size", size)?;
        start(self.mask_geometry.cast()?, "Size", size)?;
        start(self.mask_visual.cast()?, "Size", size)?;
        start(self.mask_surface.cast()?, "SourceSize", size)
    }

    /// Casts the shadow of a plate at `plate` (x, y, width, height in the plate window's pixels),
    /// at once or along `motion` (the same timing as the plate's own).
    pub fn follow(&self, plate: (f32, f32, f32, f32), radius: f32, motion: Option<(&Compositor, u64)>) -> Result<()> {
        let m = self.margin as f32;
        let offset = Vector3 { X: m + plate.0, Y: m + plate.1, Z: 0.0 };
        let size = Vector2 { X: plate.2, Y: plate.3 };
        self.mask_geometry.SetCornerRadius(Vector2 { X: radius, Y: radius })?;
        match motion {
            None => {
                self.caster.SetOffset(offset)?;
                self.caster.SetSize(size)?;
                self.mask_geometry.SetSize(size)?;
                self.mask_visual.SetSize(size)?;
                self.mask_surface.SetSourceSize(size)
            }
            Some((c, ms)) => {
                crate::animate_v3(c, &self.caster.cast()?, "Offset", offset, ms)?;
                crate::animate_v2(c, &self.caster.cast()?, "Size", size, ms)?;
                crate::animate_v2(c, &self.mask_geometry.cast()?, "Size", size, ms)?;
                crate::animate_v2(c, &self.mask_visual.cast()?, "Size", size, ms)?;
                crate::animate_v2(c, &self.mask_surface.cast()?, "SourceSize", size, ms)
            }
        }
    }

    /// Moves and sizes the shadow for a plate at (`x`, `y`), `w` x `h`, with corners of `radius`.
    /// `visible` shows it (on top of the other topmost windows) or hides it.
    pub fn place(&self, x: i32, y: i32, w: i32, h: i32, radius: f32, visible: bool) -> Result<()> {
        let m = self.margin;
        let (sw, sh) = (w + 2 * m, h + 2 * m);
        let size = Vector2 { X: w as f32, Y: h as f32 };
        self.mask_geometry.SetSize(size)?;
        self.mask_geometry.SetCornerRadius(Vector2 { X: radius, Y: radius })?;
        self.mask_visual.SetSize(size)?;
        self.mask_surface.SetSourceSize(size)?;
        self.caster.SetSize(size)?;
        unsafe {
            // Everything but the plate (inset a pixel so no seam shows at its antialiased edge).
            let all = CreateRectRgn(0, 0, sw, sh);
            let d = (radius * 2.0) as i32;
            let plate = CreateRoundRectRgn(m + 1, m + 1, m + w, m + h, d, d);
            CombineRgn(Some(all), Some(all), Some(plate), RGN_DIFF);
            let _ = DeleteObject(plate.into());
            SetWindowRgn(self.hwnd, Some(all), false); // the window now owns the region
            let show = if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x - m, y - m, sw, sh, SWP_NOACTIVATE | show)?;
        }
        Ok(())
    }
}
