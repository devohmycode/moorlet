//! Shares one file of the shelf with a device on the same local network: a small HTTP server
//! listens on the PC's private IPv4 address only, behind a link holding a random 128-bit key.
//! The first device of the same subnet that opens the link downloads the file; the link then
//! stops working, and in any case after 10 minutes. Nothing else is served.
//!
//! The transfer is not encrypted (plain HTTP on the local network): the key only keeps others
//! from guessing the link. Windows' firewall may ask once to let Moorlet receive connections.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::activities;

const LIFE: Duration = Duration::from_secs(10 * 60);

/// The link being served, if any.
static LINK: Mutex<Option<String>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);

/// The link of the share in progress.
pub fn link() -> Option<String> {
    LINK.lock().ok().and_then(|l| l.clone())
}

/// Ends the share in progress.
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// Whether `ip` is a private IPv4 address (10/8, 172.16/12, 192.168/16).
fn private(ip: Ipv4Addr) -> bool {
    ip.is_private()
}

/// The address of the interface that leads out (no packet is sent: a UDP « connection » only
/// picks the route).
fn local_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()? {
        SocketAddr::V4(a) => Some(*a.ip()),
        _ => None,
    }
}

/// Whether `peer` is in the same /24 as `ours` (the usual home network).
fn same_subnet(ours: Ipv4Addr, peer: Ipv4Addr) -> bool {
    ours.octets()[..3] == peer.octets()[..3]
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Starts sharing `path`; the link to open on the other device, or why it cannot.
pub fn start(path: &Path) -> Result<String, String> {
    if link().is_some() {
        return Err("Un partage est déjà en cours".to_string());
    }
    let ip = local_address().filter(|ip| private(*ip)).ok_or_else(|| "Aucun réseau local privé trouvé".to_string())?;
    let listener = TcpListener::bind((ip, 0)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let key = hex(&crate::secure::random(16));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "fichier".into());
    let url = format!("http://{ip}:{port}/{key}/{}", crate::secure::encode(&name));
    *LINK.lock().map_err(|e| e.to_string())? = Some(url.clone());
    STOP.store(false, Ordering::Relaxed);
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let handle = activities::start("Partage", &name, true);
        handle.progress(None, "En attente de l'autre appareil");
        let result = serve(listener, ip, &key, &path, &handle);
        if let Ok(mut l) = LINK.lock() {
            *l = None;
        }
        handle.finish(result);
    });
    Ok(url)
}

fn serve(listener: TcpListener, ip: Ipv4Addr, key: &str, path: &PathBuf, handle: &activities::Handle) -> Result<String, String> {
    let until = Instant::now() + LIFE;
    while Instant::now() < until {
        if STOP.load(Ordering::Relaxed) || handle.cancelled() {
            return Err("Arrêté".to_string());
        }
        match listener.accept() {
            Ok((stream, SocketAddr::V4(peer))) if same_subnet(ip, *peer.ip()) => {
                if answer(stream, key, path, handle)? {
                    return Ok(format!("Envoyé à {}", peer.ip()));
                }
            }
            // Another subnet or IPv6: dropped.
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(150)),
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Lien expiré".to_string())
}

/// Answers one request: the file for the right key (then `true`: the link is used up), a 404
/// for anything else.
fn answer(mut stream: TcpStream, key: &str, path: &PathBuf, handle: &activities::Handle) -> Result<bool, String> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut request = [0u8; 2048];
    let n = stream.read(&mut request).unwrap_or(0);
    let line = String::from_utf8_lossy(&request[..n]).lines().next().unwrap_or("").to_string();
    let target = line.split_whitespace().nth(1).unwrap_or("");
    let wanted = target.trim_start_matches('/').split('/').next().unwrap_or("");
    if !line.starts_with("GET ") || wanted != key {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return Ok(false);
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\nContent-Disposition: attachment; filename*=UTF-8''{}\r\nConnection: close\r\n\r\n",
        crate::secure::encode(&name)
    );
    stream.write_all(header.as_bytes()).map_err(|e| e.to_string())?;
    let mut sent = 0u64;
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        if handle.cancelled() || STOP.load(Ordering::Relaxed) {
            return Err("Arrêté".to_string());
        }
        let n = file.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        stream.write_all(&chunk[..n]).map_err(|e| e.to_string())?;
        sent += n as u64;
        if size > 0 {
            handle.progress(Some(sent as f32 / size as f32), "Envoi");
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subnets_and_private_addresses() {
        assert!(private(Ipv4Addr::new(192, 168, 1, 10)));
        assert!(!private(Ipv4Addr::new(8, 8, 8, 8)));
        assert!(same_subnet(Ipv4Addr::new(192, 168, 1, 10), Ipv4Addr::new(192, 168, 1, 77)));
        assert!(!same_subnet(Ipv4Addr::new(192, 168, 1, 10), Ipv4Addr::new(192, 168, 2, 77)));
        assert_eq!(hex(&[0, 255]), "00ff");
    }
}
