//! Application icons and text labels drawn into composition surfaces, the way Glassline fills its dock:
//! Direct3D 11 + Direct2D device, a CompositionGraphicsDevice made from it through
//! ICompositorInterop, and one CompositionDrawingSurface per icon, drawn through
//! ICompositionDrawingSurfaceInterop.

use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Composition::{CompositionDrawingSurface, CompositionGraphicsDevice, Compositor};
use windows::Win32::Foundation::{E_FAIL, HMODULE, POINT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{DIBSECTION, DeleteObject, GetObjectW, HGDIOBJ};
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorInterop};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY};
use windows::core::*;
use windows_numerics::Vector2;

pub struct IconPainter {
    device: CompositionGraphicsDevice,
    dwrite: IDWriteFactory,
}

/// A line of text drawn into a surface, and the surface's size in pixels.
pub struct Label {
    pub surface: CompositionDrawingSurface,
    pub width: f32,
    pub height: f32,
}

impl IconPainter {
    pub fn new(compositor: &Compositor) -> Result<Self> {
        unsafe {
            let mut d3d: Option<ID3D11Device> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
            let dxgi: IDXGIDevice = d3d.unwrap().cast()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d = factory.CreateDevice(&dxgi)?;
            let interop: ICompositorInterop = compositor.cast()?;
            let device = interop.CreateGraphicsDevice(&d2d)?;
            let dwrite = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Self { device, dwrite })
        }
    }

    pub fn dwrite(&self) -> &IDWriteFactory {
        &self.dwrite
    }

    /// An empty transparent surface of `width` x `height` pixels, to draw with `draw`.
    pub fn surface(&self, width: f32, height: f32) -> Result<CompositionDrawingSurface> {
        self.device.CreateDrawingSurface(
            Size { Width: width, Height: height },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )
    }

    /// Redraws the whole of `surface`: clears it, then calls `paint` with a device context and the
    /// offset of the surface's top-left corner in it.
    pub fn draw(&self, surface: &CompositionDrawingSurface, paint: impl FnOnce(&ID2D1DeviceContext, Vector2) -> Result<()>) -> Result<()> {
        unsafe {
            let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
            dc.SetDpi(96.0, 96.0);
            // ClearType needs an opaque background; the surface is transparent.
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            let painted = paint(&dc, Vector2 { X: offset.x as f32, Y: offset.y as f32 });
            interop.EndDraw()?;
            painted
        }
    }

    /// One line of `text` in Segoe UI semibold at `size` pixels, in `ink`, on a transparent surface
    /// just large enough to hold it.
    pub fn label(&self, text: &str, size: f32, ink: D2D1_COLOR_F) -> Result<Label> {
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let layout = self.dwrite.CreateTextLayout(&utf16, &format, 4096.0, 4096.0)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            let (width, height) = (metrics.widthIncludingTrailingWhitespace.ceil() + 2.0, metrics.height.ceil());

            let surface = self.device.CreateDrawingSurface(
                Size { Width: width, Height: height },
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                DirectXAlphaMode::Premultiplied,
            )?;
            let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
            dc.SetDpi(96.0, 96.0);
            // ClearType needs an opaque background; the surface is transparent.
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            let brush = dc.CreateSolidColorBrush(&ink, None)?;
            dc.DrawTextLayout(
                Vector2 { X: offset.x as f32 + 1.0, Y: offset.y as f32 },
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            interop.EndDraw()?;
            Ok(Label { surface, width, height })
        }
    }

    /// A count on a red pill, white and centred, `height` pixels tall: a circle for one digit,
    /// wider for more ("99+" past 99).
    pub fn badge(&self, count: u32, height: f32) -> Result<Label> {
        let text = if count > 99 { "99+".to_string() } else { count.to_string() };
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                height * 0.62,
                w!(""),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let probe = self.dwrite.CreateTextLayout(&utf16, &format, 4096.0, height)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            probe.GetMetrics(&mut metrics)?;
            let width = (metrics.width + height * 0.5).max(height).ceil();
            let height = height.ceil();
            let layout = self.dwrite.CreateTextLayout(&utf16, &format, width, height)?;
            let surface = self.surface(width, height)?;
            self.draw(&surface, |dc, at| {
                let red = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.91, g: 0.23, b: 0.21, a: 1.0 }, None)?;
                let white = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
                let r = height / 2.0;
                let pill = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: at.X, top: at.Y, right: at.X + width, bottom: at.Y + height },
                    radiusX: r,
                    radiusY: r,
                };
                dc.FillRoundedRectangle(&pill, &red);
                dc.DrawTextLayout(Vector2 { X: at.X, Y: at.Y }, &layout, &white, D2D1_DRAW_TEXT_OPTIONS_NONE);
                Ok(())
            })?;
            Ok(Label { surface, width, height })
        }
    }

    /// A `px` x `px` surface holding the shell icon of `path` (an executable, a folder, any file).
    pub fn surface_for(&self, path: &str, px: i32) -> Result<CompositionDrawingSurface> {
        self.surface_with(shell_icon_pixels(path, px)?, px)
    }

    /// A `px` x `px` surface holding `icon` (premultiplied pixels, width, height), centred.
    pub fn surface_with(&self, icon: (Vec<u8>, i32, i32), px: i32) -> Result<CompositionDrawingSurface> {
        let (pixels, w, h) = icon;
        let surface = self.device.CreateDrawingSurface(
            Size { Width: px as f32, Height: px as f32 },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        unsafe {
            let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
            dc.SetDpi(96.0, 96.0);
            dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let bitmap = dc.CreateBitmap(
                D2D_SIZE_U { width: w as u32, height: h as u32 },
                Some(pixels.as_ptr() as *const _),
                (w * 4) as u32,
                &props,
            )?;
            // Fill the surface, keeping the icon's proportions: a smaller picture (a notification
            // icon's snapshot is 16 to 20 pixels) is enlarged, not left as a dot in the middle.
            let fit = px as f32 / w.max(h) as f32;
            let (dw, dh) = (w as f32 * fit, h as f32 * fit);
            let (ox, oy) = (offset.x as f32 + (px as f32 - dw) / 2.0, offset.y as f32 + (px as f32 - dh) / 2.0);
            let dest = D2D_RECT_F { left: ox, top: oy, right: ox + dw, bottom: oy + dh };
            dc.DrawBitmap(&bitmap, Some(&dest), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
            interop.EndDraw()?;
        }
        Ok(surface)
    }
}

/// A PNG (a notification-area icon's snapshot) as premultiplied BGRA pixels, scaled to fit
/// `px` x `px` when larger.
pub fn png_pixels(png: &[u8], px: i32) -> Result<(Vec<u8>, i32, i32)> {
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(png)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        let mut source: IWICBitmapSource = frame.cast()?;
        if w as i32 > px || h as i32 > px {
            let scale = px as f32 / w.max(h) as f32;
            let (sw, sh) = (((w as f32 * scale).round() as u32).max(1), ((h as f32 * scale).round() as u32).max(1));
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&source, sw, sh, WICBitmapInterpolationModeHighQualityCubic)?;
            source = scaler.cast()?;
            (w, h) = (sw, sh);
        }
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(&source, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        converter.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
        // Windows sometimes keeps an empty picture (UniGetUI's is fully transparent): the caller
        // then falls back on the executable's own icon.
        if pixels.chunks_exact(4).all(|p| p[3] < 8) {
            return Err(Error::new(E_FAIL, "the picture is empty"));
        }
        Ok((pixels, w as i32, h as i32))
    }
}

/// The shell's icon for `path` as top-down, premultiplied BGRA pixels.
pub fn shell_icon_pixels(path: &str, px: i32) -> Result<(Vec<u8>, i32, i32)> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let hbm = factory.GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY)?;
        let mut dib = DIBSECTION::default();
        let read = GetObjectW(HGDIOBJ(hbm.0), size_of::<DIBSECTION>() as i32, Some(&mut dib as *mut _ as *mut _));
        let result = if read == 0 || dib.dsBm.bmBits.is_null() || dib.dsBm.bmBitsPixel != 32 {
            Err(Error::new(E_FAIL, "the shell icon is not a 32-bit DIB section"))
        } else {
            let (w, h, stride) = (dib.dsBm.bmWidth, dib.dsBm.bmHeight, dib.dsBm.bmWidthBytes as usize);
            let bottom_up = dib.dsBmih.biHeight > 0;
            let bits = std::slice::from_raw_parts(dib.dsBm.bmBits as *const u8, stride * h as usize);
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for row in 0..h as usize {
                let src = if bottom_up { h as usize - 1 - row } else { row };
                out.extend_from_slice(&bits[src * stride..src * stride + w as usize * 4]);
            }
            // The shell hands out straight alpha for most icons; premultiply unless a colour
            // channel never exceeds its alpha (already premultiplied).
            let straight = out.chunks_exact(4).any(|p| p[0].max(p[1]).max(p[2]) > p[3]);
            if straight {
                for p in out.chunks_exact_mut(4) {
                    let a = p[3] as u32;
                    for c in &mut p[..3] {
                        *c = ((*c as u32 * a + 127) / 255) as u8;
                    }
                }
            }
            Ok((out, w, h))
        };
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        result
    }
}
