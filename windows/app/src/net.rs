use std::ffi::c_void;
use std::io::Write;

use windows::Win32::Networking::WinHttp::*;
use windows::core::{PCWSTR, w};

use void_core::bitwarden::client::{Request, Response, Transport};

use crate::info;
use crate::web::hs;

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn open(h: *mut c_void, what: &str) -> Result<Handle, String> {
    if h.is_null() {
        Err(format!("{what}: {}", windows::core::Error::from_thread()))
    } else {
        Ok(Handle(h))
    }
}

/// HTTPS GET through WinHTTP: the system proxy and certificate store apply,
/// redirects are followed, nothing else is sent. `sink` gets the body in chunks.
pub fn get(
    url: &str,
    max: usize,
    mut sink: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let u = url::Url::parse(url).map_err(|e| e.to_string())?;
    if u.scheme() != "https" {
        return Err("https only".into());
    }
    let host = u.host_str().ok_or("no host")?;
    let mut path = u.path().to_string();
    if let Some(q) = u.query() {
        path.push('?');
        path.push_str(q);
    }
    unsafe {
        let session = open(
            WinHttpOpen(
                &hs(info::USER_AGENT),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            "open",
        )?;
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let connect = open(
            WinHttpConnect(
                session.0,
                &hs(host),
                u.port_or_known_default().unwrap_or(443),
                0,
            ),
            "connect",
        )?;
        let request = open(
            WinHttpOpenRequest(
                connect.0,
                w!("GET"),
                &hs(&path),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ),
            "request",
        )?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(|e| e.to_string())?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|e| e.to_string())?;
        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        let mut index = 0u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut len,
            &mut index,
        )
        .map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!("HTTP {status}"));
        }
        let mut total = 0usize;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut read,
            )
            .map_err(|e| e.to_string())?;
            if read == 0 {
                return Ok(());
            }
            total += read as usize;
            if total > max {
                return Err("response too large".into());
            }
            sink(&buf[..read as usize])?;
        }
    }
}

pub fn get_bytes(url: &str, max: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    get(url, max, |chunk| {
        out.write_all(chunk).map_err(|e| e.to_string())
    })?;
    Ok(out)
}

fn local(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// A single request with headers and an optional body. Plain http is allowed
/// only for a server on this machine.
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, String)],
    body: Option<(&str, &[u8])>,
    max: usize,
) -> Result<(u16, Vec<u8>), String> {
    let u = url::Url::parse(url).map_err(|e| e.to_string())?;
    let host = u.host_str().ok_or("no host")?;
    let secure = match u.scheme() {
        "https" => true,
        "http" if local(host) => false,
        _ => return Err("https only".into()),
    };
    let mut path = u.path().to_string();
    if let Some(q) = u.query() {
        path.push('?');
        path.push_str(q);
    }
    let mut head = String::new();
    for (k, v) in headers {
        if v.contains(['\r', '\n']) {
            return Err("bad header".into());
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some((ct, _)) = body {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    let head: Vec<u16> = head.encode_utf16().collect();
    let data = body.map(|(_, b)| b).unwrap_or_default();
    unsafe {
        let session = open(
            WinHttpOpen(
                &hs(info::USER_AGENT),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            "open",
        )?;
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 20_000, 60_000);
        let default_port = if secure { 443 } else { 80 };
        let connect = open(
            WinHttpConnect(
                session.0,
                &hs(host.trim_start_matches('[').trim_end_matches(']')),
                u.port().unwrap_or(default_port),
                0,
            ),
            "connect",
        )?;
        let flags = if secure {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let request = open(
            WinHttpOpenRequest(
                connect.0,
                &hs(method),
                &hs(&path),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ),
            "request",
        )?;
        let len = data.len() as u32;
        WinHttpSendRequest(
            request.0,
            (!head.is_empty()).then_some(head.as_slice()),
            (!data.is_empty()).then_some(data.as_ptr().cast()),
            len,
            len,
            0,
        )
        .map_err(|e| e.to_string())?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|e| e.to_string())?;
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        let mut index = 0u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut size,
            &mut index,
        )
        .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut read,
            )
            .map_err(|e| e.to_string())?;
            if read == 0 {
                return Ok((status as u16, out));
            }
            if out.len() + read as usize > max {
                return Err("response too large".into());
            }
            out.extend_from_slice(&buf[..read as usize]);
        }
    }
}

/// Bitwarden traffic goes through WinHTTP like everything else the app sends.
pub struct Http;

impl Transport for Http {
    fn send(&self, req: Request) -> Result<Response, String> {
        let body = req.body.as_ref().map(|(ct, b)| (*ct, b.as_slice()));
        let (status, body) = request(req.method, &req.url, &req.headers, body, 64 << 20)
            .map_err(|e| format!("Could not reach the server: {e}"))?;
        Ok(Response { status, body })
    }
}
