//! Gives moorlet.exe its icon (Icons/Moorlet.ico) and its version information (Explorer's
//! Details tab, the installer's checks), compiled by the Windows SDK's resource compiler and
//! linked into the executable. No crate is needed: `rc.exe` comes from the Windows SDK that the
//! MSVC toolchain already uses. `RC` names another compiler; without one, the build goes on with
//! a warning and an executable that has neither.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon = manifest.join("Icons").join("Moorlet.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-env-changed=RC");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Some(rc) = resource_compiler() else {
        println!("cargo:warning=rc.exe not found (Windows SDK): moorlet.exe is built without its icon and version information");
        return;
    };
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let script = out.join("moorlet.rc");
    let compiled = out.join("moorlet.res");
    fs::write(&script, resource_script(&icon, &env::var("CARGO_PKG_VERSION").unwrap())).unwrap();
    let status = Command::new(&rc).arg("/nologo").arg("/fo").arg(&compiled).arg(&script).status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", compiled.display()),
        _ => panic!("{} could not compile {}", rc.display(), script.display()),
    }
}

/// `RC` when it is set, else the newest x64 `rc.exe` of the Windows 10/11 SDK.
fn resource_compiler() -> Option<PathBuf> {
    if let Some(rc) = env::var_os("RC") {
        return Some(PathBuf::from(rc));
    }
    let root = PathBuf::from(env::var_os("ProgramFiles(x86)")?).join("Windows Kits").join("10").join("bin");
    let mut versions: Vec<PathBuf> = fs::read_dir(&root).ok()?.flatten().map(|e| e.path()).filter(|p| p.join("x64").join("rc.exe").is_file()).collect();
    versions.sort_by_key(|p| version_key(p));
    versions.pop().map(|p| p.join("x64").join("rc.exe"))
}

/// "10.0.26100.0" as numbers, so that versions sort the way they count.
fn version_key(path: &Path) -> Vec<u32> {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("").split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

/// The resource script: the icon, first so that Windows shows it for the file, and the version.
fn resource_script(icon: &Path, version: &str) -> String {
    let numbers: Vec<u16> = version.split(['.', '-', '+']).take(3).map(|n| n.parse().unwrap_or(0)).collect();
    let (major, minor, patch) = (numbers.first().copied().unwrap_or(0), numbers.get(1).copied().unwrap_or(0), numbers.get(2).copied().unwrap_or(0));
    let icon = icon.display().to_string().replace('\\', "\\\\");
    format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "devohmycode"
      VALUE "FileDescription", "Moorlet"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "moorlet"
      VALUE "LegalCopyright", "devohmycode"
      VALUE "OriginalFilename", "moorlet.exe"
      VALUE "ProductName", "Moorlet"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}
