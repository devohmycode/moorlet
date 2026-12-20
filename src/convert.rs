//! Converts files from the shelf: images with Windows' imaging component (WIC), sounds and videos
//! with FFmpeg when it is installed (Moorlet does not bring it). The result goes beside the
//! original under a free name: nothing is overwritten.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::{GUID, HSTRING};

use crate::activities;
use crate::shelf::free_path;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Image,
    Audio,
    Video,
}

pub struct Format {
    pub name: &'static str,
    pub extension: &'static str,
    pub kind: Kind,
    /// WIC's container, for images.
    container: Option<GUID>,
}

pub const FORMATS: [Format; 9] = [
    Format { name: "PNG", extension: "png", kind: Kind::Image, container: Some(GUID_ContainerFormatPng) },
    Format { name: "JPEG", extension: "jpg", kind: Kind::Image, container: Some(GUID_ContainerFormatJpeg) },
    Format { name: "BMP", extension: "bmp", kind: Kind::Image, container: Some(GUID_ContainerFormatBmp) },
    Format { name: "TIFF", extension: "tif", kind: Kind::Image, container: Some(GUID_ContainerFormatTiff) },
    Format { name: "GIF", extension: "gif", kind: Kind::Image, container: Some(GUID_ContainerFormatGif) },
    Format { name: "MP3", extension: "mp3", kind: Kind::Audio, container: None },
    Format { name: "WAV", extension: "wav", kind: Kind::Audio, container: None },
    Format { name: "MP4 (H.264)", extension: "mp4", kind: Kind::Video, container: None },
    Format { name: "WebM", extension: "webm", kind: Kind::Video, container: None },
];

const IMAGES: [&str; 11] = ["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "ico", "heic", "webp", "jxr"];
const AUDIO: [&str; 8] = ["mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "wma"];
const VIDEO: [&str; 8] = ["mp4", "mkv", "mov", "avi", "webm", "wmv", "m4v", "mpg"];

fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    if IMAGES.contains(&ext.as_str()) {
        Some(Kind::Image)
    } else if AUDIO.contains(&ext.as_str()) {
        Some(Kind::Audio)
    } else if VIDEO.contains(&ext.as_str()) {
        Some(Kind::Video)
    } else {
        None
    }
}

/// The formats every one of `paths` can be converted to, by their index in `FORMATS`.
pub fn formats_for(paths: &[PathBuf]) -> Vec<usize> {
    let kinds: Vec<Option<Kind>> = paths.iter().map(|p| kind_of(p)).collect();
    if kinds.is_empty() || kinds.iter().any(Option::is_none) {
        return Vec::new();
    }
    let ffmpeg = ffmpeg_found();
    (0..FORMATS.len())
        .filter(|&i| {
            let f = &FORMATS[i];
            kinds.iter().all(|k| match (k.unwrap(), f.kind) {
                (Kind::Image, Kind::Image) => true,
                // A video can give its sound.
                (Kind::Audio | Kind::Video, Kind::Audio) => ffmpeg,
                (Kind::Video, Kind::Video) => ffmpeg,
                _ => false,
            })
        })
        .collect()
}

/// FFmpeg's program: on the PATH, from winget, or in Program Files.
pub fn ffmpeg() -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        places.push(PathBuf::from(local).join(r"Microsoft\WinGet\Links"));
    }
    if let Some(programs) = std::env::var_os("ProgramFiles") {
        places.push(PathBuf::from(programs).join(r"ffmpeg\bin"));
    }
    places.into_iter().map(|d| d.join("ffmpeg.exe")).find(|p| p.is_file())
}

pub fn ffmpeg_found() -> bool {
    ffmpeg().is_some()
}

/// Converts `paths` to `FORMATS[format]`, one after the other, in the background.
pub fn convert(paths: Vec<PathBuf>, format: usize) {
    let Some(f) = FORMATS.get(format) else { return };
    let label = format!("{} fichier{} en {}", paths.len(), if paths.len() > 1 { "s" } else { "" }, f.name);
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let f = &FORMATS[format];
        let handle = activities::start("Conversion", &label, true);
        let mut made = Vec::new();
        let mut failed = None;
        for (n, source) in paths.iter().enumerate() {
            if handle.cancelled() {
                break;
            }
            handle.progress(Some(n as f32 / paths.len() as f32), &source.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
            let folder = source.parent().map(Path::to_path_buf).unwrap_or_default();
            let stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let out = free_path(&folder, &stem, f.extension);
            let result = match f.container {
                Some(container) => image(source, &out, &container).map_err(|e| e.message()),
                None => media(source, &out, f, &handle),
            };
            match result {
                Ok(()) => made.push(out.to_string_lossy().into_owned()),
                Err(e) => {
                    let _ = std::fs::remove_file(&out);
                    failed = Some(e);
                }
            }
        }
        crate::shelf::add(&made);
        handle.finish(match failed {
            Some(e) if made.is_empty() => Err(e),
            Some(e) => Ok(format!("{} sur {} · {e}", made.len(), paths.len())),
            None => Ok(format!("{} fichier{} à côté des originaux", made.len(), if made.len() > 1 { "s" } else { "" })),
        });
    });
}

/// An image re-encoded by WIC into `container`.
fn image(source: &Path, out: &Path, container: &GUID) -> windows::core::Result<()> {
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(source.as_os_str()), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(out.as_os_str()), GENERIC_WRITE.0)?;
        let encoder = factory.CreateEncoder(container, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut target = None;
        encoder.CreateNewFrame(&mut target, std::ptr::null_mut())?;
        let target = target.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        target.Initialize(None)?;
        target.SetSize(w, h)?;
        // The encoder picks the nearest format it supports; WriteSource converts to it.
        let mut pixels = GUID_WICPixelFormat32bppBGRA;
        target.SetPixelFormat(&mut pixels)?;
        target.WriteSource(&frame, std::ptr::null())?;
        target.Commit()?;
        encoder.Commit()?;
    }
    Ok(())
}

/// A sound or a video converted by FFmpeg (`-n`: never overwrite).
fn media(source: &Path, out: &Path, f: &Format, handle: &activities::Handle) -> Result<(), String> {
    let program = ffmpeg().ok_or_else(|| "FFmpeg introuvable".to_string())?;
    let mut c = Command::new(program);
    c.creation_flags(0x0800_0000).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c.arg("-hide_banner").arg("-loglevel").arg("error").arg("-n").arg("-i").arg(source);
    match f.extension {
        "mp3" => {
            c.args(["-vn", "-c:a", "libmp3lame", "-q:a", "2"]);
        }
        "wav" => {
            c.args(["-vn", "-c:a", "pcm_s16le"]);
        }
        "mp4" => {
            c.args(["-c:v", "libx264", "-preset", "medium", "-crf", "23", "-c:a", "aac", "-movflags", "+faststart"]);
        }
        "webm" => {
            c.args(["-c:v", "libvpx-vp9", "-crf", "32", "-b:v", "0", "-c:a", "libopus"]);
        }
        _ => {}
    }
    c.arg(out);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(_)) => return Err("FFmpeg a échoué (encodeur absent ?)".to_string()),
            Ok(None) if handle.cancelled() => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Annulée".to_string());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_follow_the_files() {
        let png = vec![PathBuf::from("a.png"), PathBuf::from("b.JPG")];
        let images = formats_for(&png);
        assert!(images.contains(&1) && images.iter().all(|&i| FORMATS[i].kind == Kind::Image));
        assert!(formats_for(&[PathBuf::from("a.txt")]).is_empty());
        assert!(formats_for(&[PathBuf::from("a.png"), PathBuf::from("b.mp3")]).is_empty());
    }

    #[test]
    #[ignore = "writes files"]
    fn a_png_becomes_a_jpeg() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let dir = std::env::temp_dir().join(format!("moorlet-convert-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A 1×1 red PNG.
        let png: [u8; 69] = [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xDE,
            0, 0, 0, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0, 0, 0x03, 0x01, 0x01, 0, 0x18, 0xDD, 0x8D, 0xB0, 0, 0, 0, 0, 0x49, 0x45, 0x4E,
            0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let source = dir.join("r.png");
        std::fs::write(&source, png).unwrap();
        image(&source, &dir.join("r.jpg"), &GUID_ContainerFormatJpeg).unwrap();
        assert!(std::fs::metadata(dir.join("r.jpg")).unwrap().len() > 100);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
