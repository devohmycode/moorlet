//! A test of the connection's speed, with Ookla's Speedtest command-line program.
//!
//! The program is not part of Moorlet: the first test downloads it from Ookla (a zip of about
//! 1 MB) into `%APPDATA%\moorlet\speedtest`, with Windows' own `curl.exe` and `tar.exe`. Each test
//! runs it with its license and its privacy notice accepted (the panel says so before the first)
//! and reads its progress line by line (`-f jsonl`), on a thread of its own.

use std::io::BufRead;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;

const DOWNLOAD: &str = "https://install.speedtest.net/app/cli/ookla-speedtest-1.2.0-win64.zip";
/// Runs a program without a console window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Where the test is.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    /// Getting Ookla's program, the first time.
    Installing,
    /// Measuring: the phase ("ping", "download", "upload"), its progress (0 to 1), and the
    /// results so far.
    Running { phase: String, progress: f32, result: Outcome },
    Done(Outcome),
    Failed(String),
}

/// What a test measured: download and upload in bits a second, the latency in milliseconds, the
/// server's name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub download: Option<f64>,
    pub upload: Option<f64>,
    pub ping: Option<f64>,
    pub server: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State::Idle);

pub fn state() -> State {
    STATE.lock().map(|s| s.clone()).unwrap_or(State::Idle)
}

fn set(state: State) {
    if let Ok(mut s) = STATE.lock() {
        *s = state;
    }
}

/// Whether Ookla's program is already there (no download before the test).
pub fn installed() -> bool {
    program().is_some_and(|p| p.is_file())
}

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("moorlet").join("speedtest"))
}

fn program() -> Option<PathBuf> {
    Some(folder()?.join("speedtest.exe"))
}

/// Starts a test, unless one is under way.
pub fn start() {
    {
        let Ok(mut s) = STATE.lock() else { return };
        if matches!(*s, State::Installing | State::Running { .. }) {
            return;
        }
        *s = if installed() { State::Running { phase: "ping".into(), progress: 0.0, result: Outcome::default() } } else { State::Installing };
    }
    std::thread::spawn(|| {
        if let Err(e) = install().and_then(|_| run()) {
            set(State::Failed(e));
        }
    });
}

/// Downloads and unpacks Ookla's program when it is not there yet.
fn install() -> Result<(), String> {
    if installed() {
        return Ok(());
    }
    let folder = folder().ok_or("dossier du profil introuvable")?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let zip = folder.join("speedtest.zip");
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32");
    let fetched = Command::new(system.join("curl.exe"))
        .args(["-sSfL", "-o"])
        .arg(&zip)
        .arg(DOWNLOAD)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| e.to_string())?;
    if !fetched.success() {
        return Err("téléchargement de Speedtest impossible".into());
    }
    let unpacked = Command::new(system.join("tar.exe")).arg("-xf").arg(&zip).arg("-C").arg(&folder).creation_flags(CREATE_NO_WINDOW).status();
    let _ = std::fs::remove_file(&zip);
    if !unpacked.map_err(|e| e.to_string())?.success() || !installed() {
        return Err("Speedtest n'a pas pu être décompressé".into());
    }
    Ok(())
}

/// Runs a test and follows its progress.
fn run() -> Result<(), String> {
    let program = program().ok_or("Speedtest introuvable")?;
    let mut child = Command::new(program)
        .args(["--accept-license", "--accept-gdpr", "-f", "jsonl", "--progress-update-interval=500"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().ok_or("pas de sortie")?;
    let mut outcome = Outcome::default();
    let mut error = None;
    for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
        match read_line(&line, &mut outcome) {
            Line::Progress(phase, progress) => set(State::Running { phase, progress, result: outcome.clone() }),
            Line::Error(message) => error = Some(message),
            Line::Other => {}
        }
    }
    let _ = child.wait();
    match error {
        Some(message) if outcome.download.is_none() => Err(message),
        _ if outcome.download.is_none() => Err("le test n'a rien mesuré".into()),
        _ => {
            set(State::Done(outcome));
            Ok(())
        }
    }
}

#[derive(Debug, PartialEq)]
enum Line {
    Progress(String, f32),
    Error(String),
    Other,
}

/// Reads one line of Speedtest's `jsonl` output into `outcome`.
fn read_line(line: &str, outcome: &mut Outcome) -> Line {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else { return Line::Other };
    let kind = value["type"].as_str().unwrap_or("");
    if let Some(name) = value["server"]["name"].as_str() {
        let place = value["server"]["location"].as_str().unwrap_or("");
        outcome.server = Some(if place.is_empty() { name.to_string() } else { format!("{name} ({place})") });
    }
    // Bandwidths are in bytes a second.
    let bits = |phase: &str| value[phase]["bandwidth"].as_f64().map(|b| b * 8.0);
    if let Some(latency) = value["ping"]["latency"].as_f64() {
        outcome.ping = Some(latency);
    }
    match kind {
        "ping" | "download" | "upload" => {
            if kind != "ping"
                && let Some(b) = bits(kind)
            {
                if kind == "download" {
                    outcome.download = Some(b);
                } else {
                    outcome.upload = Some(b);
                }
            }
            Line::Progress(kind.to_string(), value[kind]["progress"].as_f64().unwrap_or(0.0) as f32)
        }
        "result" => {
            outcome.download = bits("download").or(outcome.download);
            outcome.upload = bits("upload").or(outcome.upload);
            Line::Other
        }
        "log" if value["level"].as_str() == Some("error") => Line::Error(value["message"].as_str().unwrap_or("erreur").to_string()),
        _ => Line::Other,
    }
}

/// "2,36 Gb/s", "312 Mb/s", "8,4 Mb/s", "950 kb/s".
pub fn mbps(bits: f64) -> String {
    if bits >= 1e9 {
        format!("{:.2} Gb/s", bits / 1e9).replace('.', ",")
    } else if bits >= 100e6 {
        format!("{:.0} Mb/s", bits / 1e6)
    } else if bits >= 1e6 {
        format!("{:.1} Mb/s", bits / 1e6).replace('.', ",")
    } else {
        format!("{:.0} kb/s", bits / 1e3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_a_test() {
        let mut outcome = Outcome::default();
        let start = r#"{"type":"testStart","server":{"name":"Orange","location":"Paris"}}"#;
        assert_eq!(read_line(start, &mut outcome), Line::Other);
        assert_eq!(outcome.server.as_deref(), Some("Orange (Paris)"));
        let ping = r#"{"type":"ping","ping":{"jitter":0.5,"latency":12.3,"progress":0.5}}"#;
        assert_eq!(read_line(ping, &mut outcome), Line::Progress("ping".into(), 0.5));
        let down = r#"{"type":"download","download":{"bandwidth":12500000,"progress":0.25}}"#;
        assert_eq!(read_line(down, &mut outcome), Line::Progress("download".into(), 0.25));
        assert_eq!(outcome.download, Some(100e6));
        let result = r#"{"type":"result","ping":{"latency":11.0},"download":{"bandwidth":25000000},"upload":{"bandwidth":5000000}}"#;
        read_line(result, &mut outcome);
        assert_eq!((outcome.download, outcome.upload, outcome.ping), (Some(200e6), Some(40e6), Some(11.0)));
        let error = r#"{"type":"log","level":"error","message":"Cannot open socket"}"#;
        assert_eq!(read_line(error, &mut outcome), Line::Error("Cannot open socket".into()));
    }

    #[test]
    fn writes_speeds() {
        assert_eq!(mbps(2364e6), "2,36 Gb/s");
        assert_eq!(mbps(312.4e6), "312 Mb/s");
        assert_eq!(mbps(8.44e6), "8,4 Mb/s");
        assert_eq!(mbps(950e3), "950 kb/s");
    }
}
