//! Win32 DirectComposition overlay window management.
//!
//! Uses the extended styles verified live (click-through over a game, Independent Flip kept):
//! `WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST |
//!  WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` (`0x082800A8`), **without** calling
//! `SetLayeredWindowAttributes` (DirectComposition owns alpha).

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    HTTRANSPARENT, HWND_TOPMOST, MA_NOACTIVATE, MSG, PM_REMOVE, PeekMessageW, PostQuitMessage,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage,
    WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WINDOW_EX_STYLE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_MOUSEACTIVATE, WM_NCHITTEST, WM_QUIT, WM_SETTINGCHANGE, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::geometry::WindowPlacement;

/// Window-system events captured by `wnd_proc` and drained by the main loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEvent {
    DpiChanged(u32),
    DisplayChanged,
    Quit,
}

thread_local! {
    static PENDING_EVENTS: RefCell<Vec<WindowEvent>> = const { RefCell::new(Vec::new()) };
}

fn push_event(ev: WindowEvent) {
    PENDING_EVENTS.with(|cell| cell.borrow_mut().push(ev));
}

pub fn drain_window_events() -> Vec<WindowEvent> {
    PENDING_EVENTS.with(|cell| std::mem::take(&mut *cell.borrow_mut()))
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if new_dpi >= 96 {
                push_event(WindowEvent::DpiChanged(new_dpi));
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            push_event(WindowEvent::DisplayChanged);
            LRESULT(0)
        }
        WM_DESTROY => {
            push_event(WindowEvent::Quit);
            // SAFETY: Standard Win32 destroy notification.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            // SAFETY: Default window procedure for unhandled messages.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

/// Verified extended style mask (`0x082800A8`): cross-process click-through + MPO safe.
pub const OVERLAY_EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_NOREDIRECTIONBITMAP.0
        | WS_EX_LAYERED.0
        | WS_EX_TRANSPARENT.0
        | WS_EX_TOPMOST.0
        | WS_EX_NOACTIVATE.0
        | WS_EX_TOOLWINDOW.0,
);

/// Owned Win32 topmost click-through overlay HWND.
pub struct OverlayWindow {
    hwnd: HWND,
}

impl OverlayWindow {
    /// Enable Per-Monitor DPI Awareness v2 before creating any windows.
    pub fn init_dpi_awareness() {
        // SAFETY: Process-wide DPI awareness declaration prior to HWND creation.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    /// Create the click-through DirectComposition overlay window (initially hidden).
    pub fn create(placement: WindowPlacement) -> Result<Self, String> {
        // SAFETY: Registering our window class and creating a top-level popup HWND with the verified flags.
        // We intentionally do NOT call `SetLayeredWindowAttributes` (DirectComposition owns alpha).
        unsafe {
            let hinstance =
                GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
            let class_name = w!("MillivoltNativeOverlayWindow");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            // `RegisterClassExW` returns 0 if already registered; safe to proceed.
            let _ = RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
                OVERLAY_EX_STYLE,
                class_name,
                w!("Millivolt Overlay"),
                WS_POPUP,
                placement.x,
                placement.y,
                placement.width as i32,
                placement.height as i32,
                None,
                None,
                hinstance,
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

            Ok(Self { hwnd })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Move and resize the HWND tightly to `placement`, preserving `HWND_TOPMOST` without stealing focus.
    pub fn apply_placement(&self, placement: WindowPlacement) -> Result<(), String> {
        // SAFETY: `self.hwnd` is valid; `SWP_NOACTIVATE | SWP_NOOWNERZORDER` never steals game focus.
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                placement.x,
                placement.y,
                placement.width as i32,
                placement.height as i32,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
            .map_err(|e| format!("SetWindowPos failed: {e}"))
        }
    }

    /// Move the overlay back to the top of the `HWND_TOPMOST` band without moving, resizing, or
    /// activating it. Needed because a game that is itself `WS_EX_TOPMOST` jumps above every
    /// other topmost window (including ours) whenever it is activated.
    pub fn reassert_topmost(&self) {
        // SAFETY: `self.hwnd` is valid; flags never move, resize, or activate the window.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    /// Opaque identity of the current foreground window (0 when none), used to detect focus
    /// changes cheaply without any hook.
    pub fn foreground_window_id() -> isize {
        // SAFETY: `GetForegroundWindow` has no preconditions.
        unsafe { GetForegroundWindow().0 as isize }
    }

    /// Show (`SW_SHOWNOACTIVATE`) or hide (`SW_HIDE`) the window without activating it.
    pub fn set_visible(&self, visible: bool) {
        let cmd = if visible { SW_SHOWNOACTIVATE } else { SW_HIDE };
        // SAFETY: `self.hwnd` is valid.
        unsafe {
            let _ = ShowWindow(self.hwnd, cmd);
        }
    }

    /// Configure OBS/Discord capture exclusion via `SetWindowDisplayAffinity`.
    pub fn set_exclude_capture(&self, exclude: bool) -> Result<(), String> {
        let affinity = if exclude {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        // SAFETY: `self.hwnd` is valid and owned by this process.
        unsafe {
            SetWindowDisplayAffinity(self.hwnd, affinity)
                .map_err(|e| format!("SetWindowDisplayAffinity({exclude}) failed: {e}"))
        }
    }

    /// Drain all queued Win32 messages without blocking; returns `true` if `WM_QUIT` was received.
    pub fn pump_messages(&self) -> bool {
        let mut msg = MSG::default();
        let mut quit = false;
        // SAFETY: Standard non-blocking Win32 message pump on the window-owning thread.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    quit = true;
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        quit
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: `self.hwnd` was created by `CreateWindowExW` and is destroyed once on drop.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_ex_style_matches_o7_verified_bitmask() {
        assert_eq!(OVERLAY_EX_STYLE.0, 0x0828_00A8);
    }
}
