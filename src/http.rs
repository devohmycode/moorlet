//! A plain HTTPS GET through WinHTTP, Windows' HTTP client for services, which follows the
//! system's proxy and certificate settings. (The WinRT HttpClient refused open-meteo.com's
//! certificate chain on this PC, with a "secure failure", where WinHTTP and SChannel accept it.)

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Networking::WinHttp::*;
use windows::core::*;

/// Closes a WinHTTP handle when dropped.
struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn check(handle: *mut core::ffi::c_void) -> Result<Handle> {
    if handle.is_null() { Err(Error::from_thread()) } else { Ok(Handle(handle)) }
}

/// The body of `https://{host}{path}` as text; an error for any status other than 200.
pub fn get(host: &str, path: &str) -> Result<String> {
    let response = request(host, path, "Moorlet/0.1", &[])?;
    if response.status != 200 {
        return Err(Error::new(E_FAIL, format!("HTTP {}", response.status)));
    }
    Ok(response.body)
}

/// A response whatever its status, with the seconds a 429 asks to wait.
pub struct Response {
    pub status: u32,
    pub body: String,
    pub retry_after: Option<u64>,
}

/// A GET of `https://{host}{path}` as `agent`, with extra `headers` (name, value).
pub fn request(host: &str, path: &str, agent: &str, headers: &[(&str, &str)]) -> Result<Response> {
    send("GET", host, path, agent, headers, None)
}

/// A request of `method` (GET, POST…) to `https://{host}{path}` as `agent`, with extra `headers`
/// (name, value) and a `body` (its Content-Type goes in `headers`).
pub fn send(method: &str, host: &str, path: &str, agent: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Response> {
    unsafe {
        let session = check(WinHttpOpen(&HSTRING::from(agent), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        let connection = check(WinHttpConnect(session.0, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0))?;
        let request = check(WinHttpOpenRequest(
            connection.0,
            &HSTRING::from(method),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let extra: Vec<u16> = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect::<String>().encode_utf16().collect();
        let (data, length) = match body {
            Some(b) => (Some(b.as_ptr() as *const core::ffi::c_void), b.len() as u32),
            None => (None, 0),
        };
        WinHttpSendRequest(request.0, if extra.is_empty() { None } else { Some(&extra) }, data, length, length, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;

        let mut status = 0u32;
        let mut size = 4u32;
        let mut index = 0u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut size,
            &mut index,
        )?;
        let mut retry = 0u32;
        let mut size = 4u32;
        let mut index = 0u32;
        let retry_after = WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_RETRY_AFTER | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut retry as *mut u32 as *mut _),
            &mut size,
            &mut index,
        )
        .ok()
        .map(|_| retry as u64);

        let mut body = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(request.0, chunk.as_mut_ptr() as *mut _, chunk.len() as u32, &mut read)?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
        }
        let body = String::from_utf8(body).map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        Ok(Response { status, body, retry_after })
    }
}
