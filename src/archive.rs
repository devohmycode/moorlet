//! ZIP archives from the file shelf, made and opened by Windows' own `tar.exe` (bsdtar), which
//! reads and writes ZIP. Before extracting, the archive's list is checked: at most 5 000 entries
//! and 1 GiB once extracted, and no entry may leave the destination folder (absolute paths, `..`,
//! drive letters). Nothing is ever overwritten: the result gets a free name beside its source.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::activities;
use crate::shelf::free_path;

const NO_WINDOW: u32 = 0x0800_0000;
const MAX_ENTRIES: usize = 5_000;
const MAX_BYTES: u64 = 1 << 30;

fn tar() -> Command {
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let mut c = Command::new(system.join("System32").join("tar.exe"));
    c.creation_flags(NO_WINDOW).stdin(Stdio::null());
    c
}

pub fn is_zip(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// Runs `command`, stopping it if the user cancels `handle`; its output, or why it failed.
fn run(mut command: Command, handle: &activities::Handle) -> Result<String, String> {
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("tar.exe : {e}"))?;
    // The output is read on its own thread, so that a long list cannot fill the pipe and block tar.
    let mut out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        // tar writes in the console's code page: names with accents may not be UTF-8.
        let mut bytes = Vec::new();
        if let Some(out) = out.as_mut() {
            let _ = std::io::Read::read_to_end(out, &mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = reader.join().unwrap_or_default();
                if status.success() {
                    return Ok(text);
                }
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut e, &mut err);
                }
                return Err(err.lines().next().unwrap_or("tar.exe a échoué").to_string());
            }
            Ok(None) if handle.cancelled() => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Annulée".to_string());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Compresses `paths` into a ZIP beside the first, in the background.
pub fn zip(paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    let folder = paths[0].parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = if paths.len() == 1 { paths[0].file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { "Archive".to_string() };
    let out = free_path(&folder, &stem, "zip");
    let label = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    std::thread::spawn(move || {
        let handle = activities::start("Compression", &label, true);
        handle.progress(None, &format!("{} élément{}", paths.len(), if paths.len() > 1 { "s" } else { "" }));
        let mut c = tar();
        c.arg("-a").arg("-c").arg("-f").arg(&out);
        // Each item from its own folder, so the archive holds its name only.
        for p in &paths {
            if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
                c.arg("-C").arg(parent).arg(name);
            }
        }
        match run(c, &handle) {
            Ok(_) => {
                crate::shelf::add(&[out.to_string_lossy().into_owned()]);
                handle.finish(Ok(format!("Écrit dans {}", folder.display())));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&out);
                handle.finish(Err(e));
            }
        }
    });
}

/// One line of `tar -tv`: its size and its name (the ninth field onward, spaces included).
fn size_and_name(line: &str) -> Option<(u64, String)> {
    let mut rest = line.trim_start();
    let mut fields = Vec::new();
    for _ in 0..8 {
        let end = rest.find(char::is_whitespace)?;
        fields.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    Some((fields[4].parse().ok()?, rest.to_string()))
}

/// Why an entry may not be extracted, if it may not.
fn unsafe_name(name: &str) -> bool {
    let n = name.replace('\\', "/");
    n.starts_with('/') || n.contains(':') || n.split('/').any(|part| part == "..")
}

/// Checks the list `tar -tv` gave: the reason to refuse it, if any.
pub fn check(listing: &str) -> Result<(), String> {
    let mut count = 0usize;
    let mut total = 0u64;
    for line in listing.lines().filter(|l| !l.trim().is_empty()) {
        let (size, name) = size_and_name(line).ok_or_else(|| "Liste de l'archive illisible".to_string())?;
        count += 1;
        total += size;
        if unsafe_name(&name) {
            return Err(format!("Chemin refusé dans l'archive : {name}"));
        }
        if count > MAX_ENTRIES {
            return Err("Plus de 5 000 entrées".to_string());
        }
        if total > MAX_BYTES {
            return Err("Plus de 1 Gio une fois extraite".to_string());
        }
    }
    Ok(())
}

/// Extracts `zip` into `dest`, which exists, once its list has passed `check`; waits for the end.
pub fn extract_into(zip: &Path, dest: &Path, handle: &activities::Handle) -> Result<(), String> {
    let mut list = tar();
    list.arg("-tv").arg("-f").arg(zip);
    check(&run(list, handle)?)?;
    let mut c = tar();
    c.arg("-x").arg("-f").arg(zip).arg("-C").arg(dest);
    run(c, handle).map(|_| ())
}

/// Extracts `zip` into a new folder beside it, in the background.
pub fn extract(zip: PathBuf) {
    let folder = zip.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = zip.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Archive".into());
    let label = zip.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    std::thread::spawn(move || {
        let handle = activities::start("Compression", &format!("Extraction de {label}"), true);
        handle.progress(None, "Vérification de l'archive");
        let mut list = tar();
        list.arg("-tv").arg("-f").arg(&zip);
        let listing = match run(list, &handle) {
            Ok(l) => l,
            Err(e) => return handle.finish(Err(e)),
        };
        if let Err(e) = check(&listing) {
            return handle.finish(Err(e));
        }
        let dest = free_path(&folder, &stem, "");
        if let Err(e) = std::fs::create_dir_all(&dest) {
            return handle.finish(Err(e.to_string()));
        }
        handle.progress(None, "Extraction");
        let mut c = tar();
        c.arg("-x").arg("-f").arg(&zip).arg("-C").arg(&dest);
        match run(c, &handle) {
            Ok(_) => {
                crate::shelf::add(&[dest.to_string_lossy().into_owned()]);
                handle.finish(Ok(format!("Dans {}", dest.display())));
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dest);
                handle.finish(Err(e));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listings_are_checked() {
        let ok = "-rw-rw-rw-  0 0      0         1234 Dec 18 10:00 dossier/mon fichier.txt\n";
        assert_eq!(size_and_name(ok.trim_end()), Some((1234, "dossier/mon fichier.txt".to_string())));
        assert!(check(ok).is_ok());
        assert!(check("-rw-rw-rw-  0 0 0 1 Dec 18 10:00 ../evil.txt").is_err());
        assert!(check("-rw-rw-rw-  0 0 0 1 Dec 18 10:00 C:/evil.txt").is_err());
        assert!(check("-rw-rw-rw-  0 0 0 2000000000 Dec 18 10:00 big.bin").is_err());
    }

    #[test]
    #[ignore = "writes and runs tar.exe"]
    fn a_zip_comes_back() {
        let dir = std::env::temp_dir().join(format!("moorlet-zip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a b.txt");
        std::fs::write(&file, "bonjour").unwrap();
        let handle = activities::start("Essai", "zip", false);
        let mut c = tar();
        c.arg("-a").arg("-c").arg("-f").arg(dir.join("x.zip")).arg("-C").arg(&dir).arg("a b.txt");
        run(c, &handle).unwrap();
        let mut l = tar();
        l.arg("-tv").arg("-f").arg(dir.join("x.zip"));
        let listing = run(l, &handle).unwrap();
        assert!(check(&listing).is_ok(), "{listing}");
        assert!(listing.contains("a b.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
