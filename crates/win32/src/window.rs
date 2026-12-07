//! Safe Win32 helpers for foreground-window inspection, process image name/liveness queries,
//! and read-only loaded-module graphics API detection (H1-compliant: no injection, no hooking,
//! no process memory reads).

use std::path::Path;

use millivolt_shared::GraphicsApi;
use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowThreadProcessId,
    IsIconic, WS_EX_TOOLWINDOW,
};
use windows::core::PWSTR;

/// Metadata about the current foreground top-level window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForegroundWindowInfo {
    pub pid: u32,
    pub exe_name: String,
    pub class_name: String,
    pub is_tool_window: bool,
    pub is_minimized: bool,
}

/// Inspect the current foreground window and owning process basename.
pub fn query_foreground_window() -> Option<ForegroundWindowInfo> {
    // SAFETY: `GetForegroundWindow` has no preconditions and returns null if no foreground window.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }

    let mut pid = 0u32;
    // SAFETY: `hwnd` is non-null and `pid` is a valid out-pointer.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }

    let exe_name = query_process_basename(pid)?;

    // SAFETY: `hwnd` is a valid window handle; `GetWindowLongW` returns 0 if unavailable.
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    let is_tool_window = (ex_style & WS_EX_TOOLWINDOW.0) != 0;

    // SAFETY: `hwnd` is a valid window handle.
    let is_minimized = unsafe { IsIconic(hwnd) }.as_bool();

    let mut class_buf = [0u16; 128];
    // SAFETY: `class_buf` is a valid writable UTF-16 buffer of length 128.
    let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) } as usize;
    let class_name = String::from_utf16_lossy(&class_buf[..class_len.min(class_buf.len())]);

    Some(ForegroundWindowInfo {
        pid,
        exe_name,
        class_name,
        is_tool_window,
        is_minimized,
    })
}

/// Resolve the executable basename (e.g. `Hades2.exe`) for a running PID using
/// `PROCESS_QUERY_LIMITED_INFORMATION` (read-only, non-elevated where permitted).
pub fn query_process_basename(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Standard read-only `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION`.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `handle` is valid and `buf` holds `len` UTF-16 code units.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
    };
    // SAFETY: `handle` was opened by `OpenProcess` and is closed once.
    unsafe {
        let _ = CloseHandle(handle);
    }
    if !ok || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&full)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

/// Return `true` if `pid` refers to a currently running process.
pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: Standard read-only `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION`.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let mut exit_code = 0u32;
    // SAFETY: `handle` is valid and `exit_code` is a valid out-pointer.
    let alive = unsafe { GetExitCodeProcess(handle, &mut exit_code).is_ok() }
        && exit_code == STILL_ACTIVE.0 as u32;
    // SAFETY: `handle` was opened by `OpenProcess` and is closed once.
    unsafe {
        let _ = CloseHandle(handle);
    }
    alive
}

/// Read-only inspection of loaded DLL basenames in `pid` via `CreateToolhelp32Snapshot`
/// (`TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32`) to enrich PresentMon's `DXGI` runtime into
/// `D3D12`, `D3D11`, `Vulkan`, `D3D9`, or `OpenGL`.
///
/// Strictly H1-compliant: zero injection, zero hooking, zero target memory reads.
/// Returns `None` cleanly if access is denied (e.g. kernel anti-cheat protected processes) so the
/// caller falls back to PresentMon's `DXGI` / `D3D9` classification.
pub fn detect_graphics_api_from_modules(pid: u32) -> Option<GraphicsApi> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Standard read-only Win32 ToolHelp module snapshot for `pid`.
    let snap =
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) }.ok()?;

    let mut entry = MODULEENTRY32W {
        dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };

    let mut has_d3d12 = false;
    let mut has_vulkan = false;
    let mut has_d3d11 = false;
    let mut has_d3d9 = false;
    let mut has_opengl = false;

    // SAFETY: `snap` is a valid snapshot handle and `entry.dwSize` is initialized.
    if unsafe { Module32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let end = entry
                .szModule
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szModule.len());
            let name = String::from_utf16_lossy(&entry.szModule[..end]).to_ascii_lowercase();
            match name.as_str() {
                "d3d12.dll" | "d3d12core.dll" => has_d3d12 = true,
                "vulkan-1.dll" => has_vulkan = true,
                "d3d11.dll" => has_d3d11 = true,
                "d3d9.dll" => has_d3d9 = true,
                "opengl32.dll" => has_opengl = true,
                _ => {}
            }
            // SAFETY: `snap` and `entry` remain valid for enumeration.
            if unsafe { Module32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }

    // SAFETY: `snap` was returned by `CreateToolhelp32Snapshot` and is closed once.
    unsafe {
        let _ = CloseHandle(snap);
    }

    // Priority order: explicit modern APIs beat D3D11/OpenGL compatibility wrappers.
    if has_vulkan {
        Some(GraphicsApi::Vulkan)
    } else if has_d3d12 {
        Some(GraphicsApi::D3d12)
    } else if has_d3d11 {
        Some(GraphicsApi::D3d11)
    } else if has_d3d9 {
        Some(GraphicsApi::D3d9)
    } else if has_opengl {
        Some(GraphicsApi::OpenGl)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_alive_and_has_basename() {
        let pid = std::process::id();
        assert!(is_process_alive(pid));
        let name = query_process_basename(pid).expect("current process basename must resolve");
        assert!(name.to_ascii_lowercase().ends_with(".exe"));
    }
}
