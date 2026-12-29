//! Safe Win32 helpers for foreground-window inspection and read-only process image name /
//! liveness queries (no injection, no hooking, no cross-process memory reads).

use std::path::Path;

use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT, STILL_ACTIVE};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindowInfo, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, WINDOWINFO,
    WS_EX_TOOLWINDOW,
};
use windows::core::PWSTR;

use crate::monitor::ScreenRect;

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

/// The process that owns the foreground window. Much cheaper than [`query_foreground_window`],
/// which also opens the process to read its name.
pub fn foreground_pid() -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: Neither call has preconditions: without a foreground window `pid` stays 0. `pid` is
    // a valid out-pointer.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
    }
    (pid != 0).then_some(pid)
}

/// The current foreground window, its owning process and its monitor. `monitor` is an opaque
/// `HMONITOR` value, only meaningful for equality with other values from this module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForegroundPlacement {
    /// Raw window handle.
    pub window: isize,
    pub pid: u32,
    pub monitor: isize,
    /// The window is maximized or covers at least its monitor's work area, so whatever is
    /// behind it on that monitor is hidden. The Start menu, search and most dialogs don't.
    pub fills_monitor: bool,
}

fn has_class(hwnd: HWND, expected: &str) -> bool {
    let mut name = [0u16; 64];
    // SAFETY: The buffer is writable and a stale window returns zero.
    let len = unsafe { GetClassNameW(hwnd, &mut name) } as usize;
    name[..len].iter().copied().eq(expected.encode_utf16())
}

/// Win+Shift+S gives focus to a tool window while its capture surface covers the game.
/// Check the companion window in the same process, since XamlWindow alone is generic.
/// Neither window needs to be visible yet when focus changes.
pub fn is_snipping_surface(window: isize) -> bool {
    let hwnd = HWND(window as *mut _);
    // SAFETY: Both queries accept stale handles and only read window metadata.
    let style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if style & WS_EX_TOOLWINDOW.0 == 0 {
        return false;
    }
    if has_class(hwnd, "SnipOverlayRootWindow") {
        return true;
    }
    if !has_class(hwnd, "XamlWindow") {
        return false;
    }

    struct Search {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn find_root(hwnd: HWND, param: LPARAM) -> BOOL {
        // SAFETY: The synchronous enumeration below keeps the search alive.
        let search = unsafe { &mut *(param.0 as *mut Search) };
        let mut pid = 0;
        // SAFETY: The enumerated handle is read only and pid is a valid out-pointer.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        search.found = pid == search.pid && has_class(hwnd, "SnipOverlayRootWindow");
        BOOL::from(!search.found)
    }
    let mut search = Search {
        pid: 0,
        found: false,
    };
    // SAFETY: The search outlives both calls. Finding the root stops enumeration early.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut search.pid));
        if search.pid != 0 {
            let _ = EnumWindows(Some(find_root), LPARAM(&raw mut search as isize));
        }
    }
    search.found
}

/// Windows Alt+Tab task switcher overlay. Transient shell UI that covers the screen while
/// Alt+Tab is held down; the game stays behind it until another window is chosen.
pub fn is_task_switcher(window: isize) -> bool {
    let hwnd = HWND(window as *mut _);
    has_class(hwnd, "MultitaskingViewFrame")
        || has_class(hwnd, "TaskSwitcherWnd")
        || has_class(hwnd, "XamlExplorerHostIslandWindow")
}

/// Where the foreground window is: its handle, its owning PID, the monitor it is mostly on and
/// whether it fills that monitor.
pub fn foreground_placement() -> Option<ForegroundPlacement> {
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
    // SAFETY: `hwnd` is a valid window; NEAREST always returns a monitor.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut rect = RECT::default();
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `hwnd` and `monitor` are valid handles; the out-pointers are valid locals.
    let fills_monitor = unsafe {
        IsZoomed(hwnd).as_bool()
            || (GetWindowRect(hwnd, &mut rect).is_ok()
                && GetMonitorInfoW(monitor, &mut info).as_bool()
                && rect.left <= info.rcWork.left
                && rect.top <= info.rcWork.top
                && rect.right >= info.rcWork.right
                && rect.bottom >= info.rcWork.bottom)
    };
    Some(ForegroundPlacement {
        window: hwnd.0 as isize,
        pid,
        monitor: monitor.0 as isize,
        fills_monitor,
    })
}

/// The windows a process shows, as far as the overlay cares.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessWindows {
    /// Monitors that one of the windows covers completely, taskbar included.
    pub fullscreen_monitors: Vec<isize>,
    /// The topmost of the windows that cover a monitor, or else the largest one.
    pub main: Option<MainWindow>,
}

/// A window and the monitor it is mostly on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MainWindow {
    /// Raw window handle.
    pub window: isize,
    pub monitor: isize,
}

impl ProcessWindows {
    /// Monitors the process is seen on: the ones it covers, or the one its main window is on.
    pub fn monitors(&self) -> &[isize] {
        match &self.main {
            Some(main) if self.fullscreen_monitors.is_empty() => {
                std::slice::from_ref(&main.monitor)
            }
            _ => &self.fullscreen_monitors,
        }
    }
}

/// Smaller windows are helpers that a program keeps open, not the one the user looks at.
const SMALLEST_MAIN_WINDOW_PX: i32 = 100;

struct WindowSearch {
    pid: u32,
    found: ProcessWindows,
    /// Area of `found.main`, or `None` once that window covers a monitor.
    largest: Option<i64>,
}

unsafe extern "system" fn collect_windows(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut WindowSearch` passed by `windows_of_process`, which outlives
    // the synchronous `EnumWindows` call.
    let search = unsafe { &mut *(lparam.0 as *mut WindowSearch) };
    let mut pid = 0u32;
    // SAFETY: `hwnd` comes from `EnumWindows`; `pid` is a valid local.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != search.pid || !in_view(hwnd) {
        return BOOL(1);
    }
    let Some((rect, monitor, info)) = placement_of(hwnd) else {
        return BOOL(1);
    };
    let this = MainWindow {
        window: hwnd.0 as isize,
        monitor: monitor.0 as isize,
    };
    if contains(&rect, &info.rcMonitor) {
        // `EnumWindows` starts with the window on top, so the first match stays.
        if search.found.fullscreen_monitors.is_empty() {
            search.found.main = Some(this);
            search.largest = None;
        }
        if !search.found.fullscreen_monitors.contains(&this.monitor) {
            search.found.fullscreen_monitors.push(this.monitor);
        }
        return BOOL(1);
    }
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    // SAFETY: Reads a window style; a stale handle gives 0.
    let tool = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW.0 != 0;
    if tool || width.min(height) < SMALLEST_MAIN_WINDOW_PX {
        return BOOL(1);
    }
    let area = i64::from(width) * i64::from(height);
    if search.found.fullscreen_monitors.is_empty() && search.largest.is_none_or(|l| area > l) {
        search.found.main = Some(this);
        search.largest = Some(area);
    }
    BOOL(1)
}

/// The window's rectangle, the monitor it is mostly on and that monitor's own rectangles.
fn placement_of(hwnd: HWND) -> Option<(RECT, HMONITOR, MONITORINFO)> {
    let mut rect = RECT::default();
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Any handle is accepted, NEAREST always returns a monitor, and both out-pointers are
    // valid locals.
    unsafe {
        GetWindowRect(hwnd, &mut rect).ok()?;
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info)
            .as_bool()
            .then_some((rect, monitor, info))
    }
}

fn contains(outer: &RECT, inner: &RECT) -> bool {
    outer.left <= inner.left
        && outer.top <= inner.top
        && outer.right >= inner.right
        && outer.bottom >= inner.bottom
}

fn in_view(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: All three only read and accept any handle; the last writes the 4 bytes it is told of.
    unsafe {
        IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && (DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                std::mem::size_of::<u32>() as u32,
            )
            .is_err()
                || cloaked == 0)
    }
}

/// Whether a window (raw handle value) is shown: open, not minimized, and not kept hidden by
/// Windows, as on another virtual desktop.
pub fn is_window_in_view(hwnd: isize) -> bool {
    in_view(HWND(hwnd as *mut core::ffi::c_void))
}

/// The windows in view of `pid`. Only reads the window list, never the process.
pub fn windows_of_process(pid: u32) -> ProcessWindows {
    let mut search = WindowSearch {
        pid,
        found: ProcessWindows::default(),
        largest: None,
    };
    if pid != 0 {
        // SAFETY: The callback only dereferences `lparam` as `&mut WindowSearch`, which lives on
        // this stack frame for the whole synchronous enumeration.
        unsafe {
            let _ = EnumWindows(
                Some(collect_windows),
                LPARAM(&mut search as *mut WindowSearch as isize),
            );
        }
    }
    search.found
}

/// Monitors fully covered by a visible, non-minimized top-level window of `pid` (i.e. the
/// process is showing fullscreen or borderless-fullscreen there). Empty when it has none.
pub fn fullscreen_monitors_of_process(pid: u32) -> Vec<isize> {
    windows_of_process(pid).fullscreen_monitors
}

/// Where a program that runs in a window draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowedArea {
    /// The inside of the window, without its title bar and borders, as far as it is on the
    /// monitor and not behind the taskbar. Empty if none of it is.
    pub area: ScreenRect,
    /// The whole monitor the window is mostly on.
    pub monitor: ScreenRect,
}

/// The inside of the window `hwnd` (raw handle value), or `None` if it covers its monitor or is
/// gone.
pub fn windowed_area(hwnd: isize) -> Option<WindowedArea> {
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    let (rect, _, monitor) = placement_of(hwnd)?;
    if contains(&rect, &monitor.rcMonitor) {
        return None;
    }
    let mut info = WINDOWINFO {
        cbSize: std::mem::size_of::<WINDOWINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized and `info` is a valid local.
    unsafe { GetWindowInfo(hwnd, &mut info) }.ok()?;
    let inside = inside_of(&rect, &info.rcWindow, &info.rcClient);
    let work = monitor.rcWork;
    let (left, top) = (inside.left.max(work.left), inside.top.max(work.top));
    Some(WindowedArea {
        area: ScreenRect {
            left,
            top,
            right: inside.right.min(work.right).max(left),
            bottom: inside.bottom.min(work.bottom).max(top),
        },
        monitor: ScreenRect {
            left: monitor.rcMonitor.left,
            top: monitor.rcMonitor.top,
            right: monitor.rcMonitor.right,
            bottom: monitor.rcMonitor.bottom,
        },
    })
}

/// The part of `rect` that `client` is of `window`. Microsoft doesn't document whether
/// `GetWindowInfo` counts in screen pixels for a program that Windows scales up, so only the
/// proportions are taken from it. In the usual case both rectangles of the window are the same,
/// and the result is `client`.
fn inside_of(rect: &RECT, window: &RECT, client: &RECT) -> RECT {
    let part = |from: i32, to: i32, start: i32, end: i32, at: i32| {
        let length = i64::from(end - start);
        if length <= 0 {
            return from;
        }
        from + (i64::from(at - start) * i64::from(to - from) / length) as i32
    };
    let x = |at| part(rect.left, rect.right, window.left, window.right, at);
    let y = |at| part(rect.top, rect.bottom, window.top, window.bottom, at);
    RECT {
        left: x(client.left),
        top: y(client.top),
        right: x(client.right),
        bottom: y(client.bottom),
    }
}

/// Whether the top-level window `hwnd` (raw handle value) is minimized. A stale or zero handle
/// reports `false`.
pub fn is_window_minimized(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: `IsIconic` only reads window state; an invalid handle simply returns FALSE.
    unsafe { IsIconic(HWND(hwnd as *mut core::ffi::c_void)) }.as_bool()
}

/// Whether the top-level window `hwnd` (raw handle value) is visible. A stale or zero handle
/// reports `false`.
pub fn is_window_visible(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: `IsWindowVisible` only reads window state; an invalid handle simply returns FALSE.
    unsafe { IsWindowVisible(HWND(hwnd as *mut core::ffi::c_void)) }.as_bool()
}

/// Resolve the executable basename (e.g. `Hades2.exe`) for a running PID using
/// `PROCESS_QUERY_LIMITED_INFORMATION` (read-only, non-elevated where permitted).
pub fn query_process_basename(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Standard read-only `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION`.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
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

    #[test]
    fn fullscreen_query_is_empty_for_windowless_or_invalid_processes() {
        assert!(fullscreen_monitors_of_process(0).is_empty());
        // The test runner owns no fullscreen window.
        assert!(fullscreen_monitors_of_process(std::process::id()).is_empty());
    }

    #[test]
    fn the_inside_of_a_window_is_the_same_at_any_scaling() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let window = rect(100, 200, 916, 839);
        let client = rect(108, 231, 908, 831);
        assert_eq!(inside_of(&window, &window, &client), client);
        // Windows draws the program twice as large, and tells its own sizes.
        assert_eq!(
            inside_of(&rect(200, 400, 1832, 1678), &window, &client),
            rect(216, 462, 1816, 1662)
        );
        assert_eq!(
            inside_of(&window, &RECT::default(), &RECT::default()),
            rect(100, 200, 100, 200)
        );
    }
}
