//! Minimal WinHTTP HTTPS GET for the vetted Component Manager (AGENTS.md §7.B).
//!
//! One call performs exactly one request: automatic redirects are disabled
//! (`WINHTTP_OPTION_REDIRECT_POLICY_NEVER`) so the caller re-checks every `Location` against the
//! hardcoded host allowlist before following it. TLS validation uses the Windows certificate store
//! and the system proxy (`WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`). The body is streamed into a
//! caller-supplied writer and aborted as soon as it exceeds `max_bytes`.

use std::io::Write;

use windows::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

use crate::{Win32Error, to_wide_str};

/// Result of one HTTPS request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpGetResult {
    pub status: u16,
    /// `Location` header of a 3xx response.
    pub location: Option<String>,
    /// Body bytes written to the sink (2xx only).
    pub bytes_written: u64,
}

struct WinHttpHandle(*mut core::ffi::c_void);

impl WinHttpHandle {
    fn new(raw: *mut core::ffi::c_void, api: &'static str) -> Result<Self, Win32Error> {
        if raw.is_null() {
            Err(Win32Error::Api {
                api,
                message: windows::core::Error::from_win32().to_string(),
            })
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a non-null WinHTTP handle owned by this wrapper, closed exactly once.
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn api_err(api: &'static str, e: windows::core::Error) -> Win32Error {
    Win32Error::Api {
        api,
        message: e.to_string(),
    }
}

/// Perform one `GET https://<host><path_and_query>` without following redirects.
///
/// `host` and `path_and_query` must come from a URL already validated against the allowlist.
/// `on_progress` receives the running byte count.
pub fn https_get_no_redirect(
    host: &str,
    path_and_query: &str,
    max_bytes: u64,
    timeout_ms: i32,
    sink: &mut dyn Write,
    on_progress: &mut dyn FnMut(u64),
) -> Result<HttpGetResult, Win32Error> {
    let agent = to_wide_str(concat!(
        "Millivolt-ComponentManager/",
        env!("CARGO_PKG_VERSION")
    ));
    let host_w = to_wide_str(host);
    let path_w = to_wide_str(path_and_query);
    let verb = to_wide_str("GET");

    // SAFETY: Every pointer passed below is a NUL-terminated UTF-16 buffer that outlives the
    // call; every returned handle is wrapped in `WinHttpHandle` and closed on all paths.
    unsafe {
        let session = WinHttpHandle::new(
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            "WinHttpOpen",
        )?;
        WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms)
            .map_err(|e| api_err("WinHttpSetTimeouts", e))?;
        let connect = WinHttpHandle::new(
            WinHttpConnect(
                session.0,
                PCWSTR(host_w.as_ptr()),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ),
            "WinHttpConnect",
        )?;
        let request = WinHttpHandle::new(
            WinHttpOpenRequest(
                connect.0,
                PCWSTR(verb.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ),
            "WinHttpOpenRequest",
        )?;
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_le_bytes();
        WinHttpSetOption(
            Some(request.0.cast_const()),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy),
        )
        .map_err(|e| api_err("WinHttpSetOption(REDIRECT_POLICY)", e))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)
            .map_err(|e| api_err("WinHttpSendRequest", e))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|e| api_err("WinHttpReceiveResponse", e))?;

        let mut status: u32 = 0;
        let mut len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut len,
            std::ptr::null_mut(),
        )
        .map_err(|e| api_err("WinHttpQueryHeaders(STATUS_CODE)", e))?;
        let status = u16::try_from(status).unwrap_or(0);

        if (300..400).contains(&status) {
            let mut buf = vec![0u16; 4096];
            let mut bytes = (buf.len() * 2) as u32;
            let location = match WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_LOCATION,
                PCWSTR::null(),
                Some(buf.as_mut_ptr().cast()),
                &mut bytes,
                std::ptr::null_mut(),
            ) {
                Ok(()) => {
                    let chars = (bytes as usize / 2).min(buf.len());
                    Some(String::from_utf16_lossy(&buf[..chars]))
                }
                Err(_) => None,
            };
            return Ok(HttpGetResult {
                status,
                location,
                bytes_written: 0,
            });
        }
        if !(200..300).contains(&status) {
            return Ok(HttpGetResult {
                status,
                location: None,
                bytes_written: 0,
            });
        }

        let mut total: u64 = 0;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read: u32 = 0;
            WinHttpReadData(
                request.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut read,
            )
            .map_err(|e| api_err("WinHttpReadData", e))?;
            if read == 0 {
                break;
            }
            total += u64::from(read);
            if total > max_bytes {
                return Err(Win32Error::Api {
                    api: "https_get_no_redirect",
                    message: format!("response body exceeds the {max_bytes}-byte limit"),
                });
            }
            sink.write_all(&buf[..read as usize])?;
            on_progress(total);
        }
        sink.flush()?;
        Ok(HttpGetResult {
            status,
            location: None,
            bytes_written: total,
        })
    }
}
