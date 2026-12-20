//! Moorlet's own updates, from the releases published on GitHub.
//!
//! A background thread reads the latest release of the repository 30 seconds after the start,
//! then once a day at most. When its version is newer than this one, the logo panel offers it.
//! Installing downloads the installer into a temporary folder, from GitHub's hosts only (each
//! redirection is checked, never followed blindly), compares its SHA-256 with the `.sha256` file
//! published beside it, and only then runs it silently: it closes Moorlet, installs over it and
//! starts it again. The hash comes from the same release as the installer, so it proves a whole
//! and intact file, not who published it.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::*;

/// Where Moorlet's releases are published: owner and repository on GitHub.
const REPOSITORY: &str = "devohmycode/moorlet";
const API_HOST: &str = "api.github.com";
/// The hosts a download may come from: the release page, then where GitHub redirects it.
const DOWNLOAD_HOSTS: [&str; 3] = ["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];
/// The User-Agent GitHub requires; nothing about the user.
const AGENT: &str = concat!("moorlet/", env!("CARGO_PKG_VERSION"));
/// The most an installer may weigh.
const INSTALLER_LIMIT: usize = 64 * 1024 * 1024;
/// The registry key the installer writes for its uninstaller.
const UNINSTALL: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Moorlet");

/// A release newer than this Moorlet.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// Its version, without the leading `v`.
    pub version: String,
    /// The download address of the installer.
    pub installer: String,
    /// The download address of the installer's `.sha256` file.
    pub checksum: String,
    /// The release's page.
    pub page: String,
}

/// What the check has found so far.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Available(Release),
    Downloading(String),
    Failed(String),
}

static STATE: Mutex<State> = Mutex::new(State::Idle);
static ENABLED: AtomicBool = AtomicBool::new(true);
static CHECK_NOW: AtomicBool = AtomicBool::new(false);

pub fn state() -> State {
    STATE.lock().map(|s| s.clone()).unwrap_or(State::Idle)
}

fn set(state: State) {
    if let Ok(mut s) = STATE.lock() {
        *s = state;
    }
}

/// The release waiting to be installed, if the check found one.
pub fn pending() -> Option<Release> {
    match state() {
        State::Available(r) => Some(r),
        _ => None,
    }
}

// ---------- Versions and addresses ----------

/// A version as (major, minor, patch, pre-release): a leading `v` and spaces are dropped, what
/// follows a `+` is ignored, and the core must be exactly three numbers.
fn parse_version(text: &str) -> Option<(u64, u64, u64, Option<String>)> {
    let text = text.trim();
    let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
    let text = text.split('+').next().unwrap_or("");
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) => (core, Some(pre.to_string())),
        None => (text, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre))
}

/// Whether `candidate` is strictly newer than `current`; a version that cannot be read never is.
fn newer(candidate: &str, current: &str) -> bool {
    let (Some(a), Some(b)) = (parse_version(candidate), parse_version(current)) else { return false };
    match (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        // The same core: a final version is newer than a pre-release of it.
        std::cmp::Ordering::Equal => match (&a.3, &b.3) {
            (None, Some(_)) => true,
            (Some(x), Some(y)) => x > y,
            _ => false,
        },
    }
}

/// `https://host/path?query` as (host in lowercase, `/path?query`); no other scheme, no
/// credentials, no port.
fn split_https(url: &str) -> Option<(String, String)> {
    let rest = url.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")).map(|_| &url[8..])?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(end);
    if host.is_empty() || host.contains(['@', ':']) {
        return None;
    }
    let path = match tail {
        "" => "/".to_string(),
        t if t.starts_with('/') => t.to_string(),
        t => format!("/{t}"),
    };
    Some((host.to_ascii_lowercase(), path))
}

/// Whether a download may come from `host`: one of the known hosts, exactly.
fn allowed(host: &str) -> bool {
    DOWNLOAD_HOSTS.contains(&host)
}

/// The hash in a `.sha256` file (`<64 hex digits>  <file>`), in lowercase, when it names `file`.
fn parse_checksum(text: &str, file: &str) -> Option<String> {
    let mut words = text.split_whitespace();
    let hash = words.next()?;
    let name = words.next()?;
    let name = name.strip_prefix('*').unwrap_or(name);
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || name != file {
        return None;
    }
    Some(hash.to_ascii_lowercase())
}

/// The installer's file name for `version`.
fn installer_name(version: &str) -> String {
    format!("Moorlet_{version}_x64-setup.exe")
}

// ---------- The latest release ----------

/// The release in the GitHub API's answer `json`, when it is a final one newer than `current`
/// with an installer and its checksum on the allowed hosts.
fn parse_release(json: &str, current: &str) -> Option<Release> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    if value["draft"].as_bool().unwrap_or(false) || value["prerelease"].as_bool().unwrap_or(false) {
        return None;
    }
    let tag = value["tag_name"].as_str()?;
    if !newer(tag, current) {
        return None;
    }
    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    // The version names the file written to disk: letters, digits, dots and dashes only.
    if !version.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    let wanted = installer_name(&version);
    let wanted_sum = format!("{wanted}.sha256");
    let assets = value["assets"].as_array()?;
    let find = |name: &str| assets.iter().find(|a| a["name"].as_str() == Some(name)).and_then(|a| a["browser_download_url"].as_str()).map(str::to_string);
    let installer = find(&wanted)?;
    let checksum = find(&wanted_sum)?;
    let page = value["html_url"].as_str()?.to_string();
    for url in [&installer, &checksum, &page] {
        let (host, _) = split_https(url)?;
        if !allowed(&host) {
            return None;
        }
    }
    Some(Release { version, installer, checksum, page })
}

/// The newest release if it is newer than this Moorlet; no release yet is not an error.
fn latest() -> std::result::Result<Option<Release>, String> {
    let response = crate::http::request(
        API_HOST,
        &format!("/repos/{REPOSITORY}/releases/latest"),
        AGENT,
        &[("Accept", "application/vnd.github+json"), ("X-GitHub-Api-Version", "2022-11-28")],
    )
    .map_err(|e| e.message())?;
    match response.status {
        200 => Ok(parse_release(&response.body, env!("CARGO_PKG_VERSION"))),
        404 => Ok(None),
        status => Err(format!("HTTP {status}")),
    }
}

// ---------- Download and check ----------

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptHash(algorithm: *mut core::ffi::c_void, secret: *const u8, secret_len: u32, input: *const u8, input_len: u32, output: *mut u8, output_len: u32) -> i32;
}

/// The pseudo-handle of the SHA-256 algorithm, which needs no provider opened.
const SHA256_ALGORITHM: usize = 65;

pub(crate) fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    let status = unsafe { BCryptHash(SHA256_ALGORITHM as *mut _, std::ptr::null(), 0, data.as_ptr(), data.len() as u32, out.as_mut_ptr(), 32) };
    (status == 0).then_some(out)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The body at `url`, following at most five redirections, each to an allowed host over HTTPS.
fn download(url: &str, limit: usize) -> std::result::Result<Vec<u8>, String> {
    download_from(url, &DOWNLOAD_HOSTS, limit, &mut |_, _| {})
}

/// The body at `url`, following at most five redirections, each over HTTPS to one of `hosts`
/// exactly; `progress` hears of the bytes received and the whole size, when known.
pub(crate) fn download_from(url: &str, hosts: &[&str], limit: usize, progress: &mut dyn FnMut(u64, Option<u64>)) -> std::result::Result<Vec<u8>, String> {
    let mut url = url.to_string();
    for _ in 0..=5 {
        let (host, path) = split_https(&url).ok_or("adresse refusée")?;
        if !hosts.contains(&host.as_str()) {
            return Err("adresse refusée".into());
        }
        let raw = crate::http::get_raw_with(&host, &path, AGENT, &[], limit, progress).map_err(|e| e.message())?;
        match raw.status {
            200 => return Ok(raw.body),
            301 | 302 | 303 | 307 | 308 => url = raw.location.ok_or("redirection sans adresse")?,
            status => return Err(format!("HTTP {status}")),
        }
    }
    Err("trop de redirections".into())
}

/// Downloads the installer of `release` into a temporary folder and checks it against the
/// published hash; the path of the file only when they agree.
fn fetch_and_verify(release: &Release) -> std::result::Result<PathBuf, String> {
    let name = installer_name(&release.version);
    let sum = download(&release.checksum, 4096)?;
    let sum = String::from_utf8(sum).map_err(|_| "empreinte illisible".to_string())?;
    let expected = parse_checksum(&sum, &name).ok_or("empreinte illisible")?;
    let installer = download(&release.installer, INSTALLER_LIMIT)?;
    let folder = std::env::temp_dir().join("moorlet-update");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let path = folder.join(&name);
    std::fs::write(&path, &installer).map_err(|e| e.to_string())?;
    // What is run is what is read back from the disk.
    let written = std::fs::read(&path).map_err(|e| e.to_string())?;
    if sha256(&written).map(|h| hex(&h)).as_deref() != Some(expected.as_str()) {
        let _ = std::fs::remove_file(&path);
        return Err("empreinte différente".into());
    }
    Ok(path)
}

/// Whether this executable is the one the installer put in its install folder (a build run from
/// `target` is not, and is never replaced).
pub fn installed_here() -> bool {
    let Some(here) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|p| p.to_string_lossy().to_lowercase())) else { return false };
    let Some(location) = install_location() else { return false };
    location.trim_end_matches('\\').to_lowercase() == here.trim_end_matches('\\')
}

/// The `InstallLocation` value the installer wrote.
fn install_location() -> Option<String> {
    unsafe {
        let mut size = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, UNINSTALL, w!("InstallLocation"), RRF_RT_REG_SZ, None, None, Some(&mut size)) != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        if RegGetValueW(HKEY_CURRENT_USER, UNINSTALL, w!("InstallLocation"), RRF_RT_REG_SZ, None, Some(data.as_mut_ptr() as *mut _), Some(&mut size))
            != ERROR_SUCCESS
        {
            return None;
        }
        let len = data.iter().position(|&c| c == 0).unwrap_or(data.len());
        Some(String::from_utf16_lossy(&data[..len]))
    }
}

// ---------- The background check ----------

/// Starts the check: 30 seconds after the start, then once a day, while updates are on.
pub fn start(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
    std::thread::spawn(|| {
        for _ in 0..30 {
            std::thread::sleep(Duration::from_secs(1));
        }
        CHECK_NOW.store(true, Ordering::Relaxed);
        let mut last: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if !ENABLED.load(Ordering::Relaxed) {
                continue;
            }
            let due = last.is_none_or(|t| t.elapsed() >= Duration::from_secs(24 * 3600));
            if !(CHECK_NOW.swap(false, Ordering::Relaxed) || due) {
                continue;
            }
            last = Some(Instant::now());
            let result = latest();
            if matches!(state(), State::Downloading(_)) {
                continue;
            }
            match result {
                Ok(Some(release)) => set(State::Available(release)),
                Ok(None) => set(State::Idle),
                // A network failure keeps what was found before.
                Err(_) => {}
            }
        }
    });
}

/// Turns the check on or off; on, it looks again right away.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
    if on {
        CHECK_NOW.store(true, Ordering::Relaxed);
    } else if !matches!(state(), State::Downloading(_)) {
        set(State::Idle);
    }
}

/// Downloads the pending release, checks it and runs its installer silently, which closes
/// Moorlet, installs over it and starts it again.
pub fn install() {
    let Some(release) = pending() else { return };
    set(State::Downloading(release.version.clone()));
    std::thread::spawn(move || {
        let result = fetch_and_verify(&release).and_then(|path| {
            std::process::Command::new(&path).args(["/S", "/UNINSTALLFIRST", "/RELAUNCH"]).spawn().map(|_| ()).map_err(|e| {
                let _ = std::fs::remove_file(&path);
                e.to_string()
            })
        });
        if let Err(e) = result {
            set(State::Failed(e));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions() {
        assert_eq!(parse_version("v0.2.0"), Some((0, 2, 0, None)));
        assert_eq!(parse_version("0.2.0"), Some((0, 2, 0, None)));
        assert_eq!(parse_version("1.2.3-beta.1"), Some((1, 2, 3, Some("beta.1".to_string()))));
        assert_eq!(parse_version("1.2.3+build"), Some((1, 2, 3, None)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("x.y.z"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn compares_versions() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.9", "0.1.10"));
        assert!(newer("1.0.0", "0.9.9"));
        assert!(newer("0.2.0", "0.2.0-beta"));
        assert!(!newer("0.2.0-beta", "0.2.0"));
        assert!(!newer("n'importe quoi", "0.1.0"));
    }

    #[test]
    fn splits_https_addresses() {
        assert_eq!(split_https("https://github.com/a/b"), Some(("github.com".to_string(), "/a/b".to_string())));
        assert_eq!(split_https("HTTPS://GitHub.com"), Some(("github.com".to_string(), "/".to_string())));
        assert_eq!(split_https("http://github.com/x"), None);
        assert_eq!(split_https("https://user@github.com/x"), None);
        assert_eq!(split_https("https://github.com:444/x"), None);
        assert_eq!(split_https("https:///x"), None);
    }

    #[test]
    fn allows_only_known_hosts() {
        assert!(allowed("github.com") && allowed("objects.githubusercontent.com") && allowed("release-assets.githubusercontent.com"));
        assert!(!allowed("evilgithub.com"));
        assert!(!allowed("github.com.evil.net"));
        assert!(!allowed("api.github.com"));
    }

    #[test]
    fn reads_the_published_checksum() {
        let hash = "ABCDEF0123456789".repeat(4);
        let line = format!("{hash}  Moorlet_0.2.0_x64-setup.exe\r\n");
        assert_eq!(parse_checksum(&line, "Moorlet_0.2.0_x64-setup.exe"), Some(hash.to_lowercase()));
        assert_eq!(parse_checksum(&line, "Moorlet_0.3.0_x64-setup.exe"), None);
        assert_eq!(parse_checksum(&format!("{}  Moorlet_0.2.0_x64-setup.exe", &hash[..63]), "Moorlet_0.2.0_x64-setup.exe"), None);
        assert_eq!(parse_checksum(&format!("{}g  Moorlet_0.2.0_x64-setup.exe", &hash[..63]), "Moorlet_0.2.0_x64-setup.exe"), None);
    }

    fn release_json(tag: &str, prerelease: bool, with_sum: bool, host: &str) -> String {
        let name = format!("Moorlet_{}_x64-setup.exe", tag.trim_start_matches('v'));
        let base = format!("https://{host}/devohmycode/moorlet/releases/download/{tag}");
        let mut assets = vec![format!(r#"{{"name":"{name}","browser_download_url":"{base}/{name}"}}"#)];
        if with_sum {
            assets.push(format!(r#"{{"name":"{name}.sha256","browser_download_url":"{base}/{name}.sha256"}}"#));
        }
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":{prerelease},"html_url":"https://github.com/devohmycode/moorlet/releases/tag/{tag}","assets":[{}]}}"#,
            assets.join(",")
        )
    }

    #[test]
    fn reads_a_release() {
        let json = release_json("v0.2.0", false, true, "github.com");
        let release = parse_release(&json, "0.1.0").expect("a newer release");
        assert_eq!(release.version, "0.2.0");
        assert!(release.installer.ends_with("Moorlet_0.2.0_x64-setup.exe"));
        assert!(release.checksum.ends_with("Moorlet_0.2.0_x64-setup.exe.sha256"));
        assert_eq!(parse_release(&json, "0.2.0"), None);
        assert_eq!(parse_release(&release_json("v0.2.0", true, true, "github.com"), "0.1.0"), None);
        assert_eq!(parse_release(&release_json("v0.2.0", false, false, "github.com"), "0.1.0"), None);
        assert_eq!(parse_release(&release_json("v0.2.0", false, true, "example.com"), "0.1.0"), None);
        // A tag that would name a file elsewhere on disk.
        assert_eq!(parse_release(&release_json("v9.9.9-a/../x", false, true, "github.com"), "0.1.0"), None);
    }

    #[test]
    fn hashes_with_sha256() {
        assert_eq!(hex(&sha256(b"").unwrap()), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc").unwrap()), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    #[ignore = "reads a real release from GitHub"]
    fn update_reads_a_real_release() {
        let response = crate::http::request(API_HOST, "/repos/cli/cli/releases/latest", AGENT, &[("Accept", "application/vnd.github+json")]).unwrap();
        assert_eq!(response.status, 200);
        let value: serde_json::Value = serde_json::from_str(&response.body).unwrap();
        println!("tag: {}", value["tag_name"]);
        let assets = value["assets"].as_array().unwrap();
        let smallest = assets.iter().min_by_key(|a| a["size"].as_u64().unwrap_or(u64::MAX)).unwrap();
        let url = smallest["browser_download_url"].as_str().unwrap();
        // Follow by hand to show the host the download ends on.
        let mut current = url.to_string();
        for _ in 0..5 {
            let (host, path) = split_https(&current).unwrap();
            println!("hop: {host}");
            assert!(allowed(&host), "host not allowed: {host}");
            let raw = crate::http::get_raw_with(&host, &path, AGENT, &[], 64 * 1024 * 1024, &mut |_, _| {}).unwrap();
            if raw.status == 200 {
                println!("{} bytes from {host}", raw.body.len());
                return;
            }
            assert!(matches!(raw.status, 301 | 302 | 303 | 307 | 308), "status {}", raw.status);
            current = raw.location.unwrap();
        }
        panic!("too many redirections");
    }
}
