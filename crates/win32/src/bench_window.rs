//! The Cold Current window of `millivolt-bench.exe`.
//!
//! A plain top-level window on its own message thread, so it stays responsive while the
//! workload keeps the GPU busy. The workload presents into it with wgpu (through
//! [`raw_window_handle`]); this module only runs the window itself:
//!
//! - Close (×) hides the window and the test carries on.
//! - `F11` switches borderless fullscreen on and off, and `Esc` leaves it.
//! - Clicks on the regions set with [`BenchWindow::set_hit_regions`] are reported by id.
//!
//! Everything else is reported as a [`BenchWindowEvent`].
//!
//! Every `unsafe` block carries a `// SAFETY:` comment.

use std::num::NonZeroIsize;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use millivolt_shared::WorkloadWindow;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
    Win32WindowHandle, WindowHandle,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
    MONITORINFO, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_F11,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWL_STYLE, GWLP_USERDATA, GetClientRect, GetCursorPos, GetMessageW, GetWindowLongPtrW,
    GetWindowPlacement, HTCLIENT, HWND_TOP, IDC_ARROW, IDC_HAND, LoadCursorW, LoadIconW,
    MINMAXINFO, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SIZE_MINIMIZED, SW_HIDE,
    SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SetCursor, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, ShowWindow, TranslateMessage,
    WINDOW_EX_STYLE, WINDOWPLACEMENT, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_EXITSIZEMOVE,
    WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE,
    WM_NCDESTROY, WM_SETCURSOR, WM_SIZE, WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::Win32Error;

/// Default client size and minimum client size, in DIPs.
const DEFAULT_CLIENT: (i32, i32) = (1280, 720);
const MIN_CLIENT: (i32, i32) = (680, 390);
/// Window background before the first frame is shown (`#070A0E`, as `0x00BBGGRR`).
const BACKGROUND: COLORREF = COLORREF(0x000E_0A07);

/// `WM_MOUSELEAVE` (winuser.h); the `windows` crate files it under the common controls.
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_VISIBLE: u32 = WM_APP + 1;
const WM_APP_FULLSCREEN: u32 = WM_APP + 2;
const WM_APP_DESTROY: u32 = WM_APP + 3;

/// What the window reports to the workload.
#[derive(Clone, Debug, PartialEq)]
pub enum BenchWindowEvent {
    /// Client area in pixels (0 × 0 while minimized) and the DPI scale (1.0 = 96 DPI).
    Resized {
        width: u32,
        height: u32,
        scale: f32,
    },
    /// Visibility, fullscreen or the window's position changed.
    Placement(WorkloadWindow),
    /// A hit region was clicked (pressed and released on the same region).
    Clicked(u32),
    /// The pointer moved onto a hit region (`None`: onto none of them).
    Hover(Option<u32>),
    Activity,
    CycleHud,
}

/// Hit regions in client pixels: `(id, [left, top, right, bottom])`.
type HitRegions = Arc<Mutex<Vec<(u32, [i32; 4])>>>;

/// An open Cold Current window. Dropping it closes the window and ends its thread, so a wgpu
/// surface made from it must be dropped first (hold it in an [`Arc`] and give the surface a
/// clone).
pub struct BenchWindow {
    hwnd: isize,
    hits: HitRegions,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// State owned by the window procedure (behind `GWLP_USERDATA`).
struct WindowData {
    events: Sender<BenchWindowEvent>,
    hits: HitRegions,
    fullscreen: bool,
    /// The windowed placement saved while fullscreen.
    restore: Option<WINDOWPLACEMENT>,
    hover: Option<u32>,
    pressed: Option<u32>,
    tracking: bool,
}

impl BenchWindow {
    /// Opens the window on a new thread with `initial`'s visibility, fullscreen and position (a
    /// position no longer on any monitor is ignored). Events go to `events`.
    pub fn open(
        title: &str,
        initial: &WorkloadWindow,
        events: Sender<BenchWindowEvent>,
    ) -> Result<Arc<Self>, Win32Error> {
        let hits: HitRegions = Arc::new(Mutex::new(Vec::new()));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, Win32Error>>();
        let title = crate::to_wide_str(title);
        let initial = initial.clone();
        let thread_hits = Arc::clone(&hits);
        let thread = std::thread::Builder::new()
            .name("cold-current-window".into())
            .spawn(move || {
                let mut data = Box::new(WindowData {
                    events,
                    hits: thread_hits,
                    fullscreen: false,
                    restore: None,
                    hover: None,
                    pressed: None,
                    tracking: false,
                });
                // The window procedure borrows `data` until `WM_NCDESTROY`; it is freed here,
                // after the message loop (or a failed create).
                match create_window(&title, &mut data) {
                    Ok(hwnd) => {
                        place(hwnd, &initial);
                        let _ = ready_tx.send(Ok(hwnd.0 as isize));
                        run_message_loop();
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
                drop(data);
            })
            .map_err(Win32Error::Io)?;
        let hwnd = ready_rx.recv().map_err(|_| Win32Error::Api {
            api: "CreateWindowExW",
            message: "the window thread ended early".into(),
        })??;
        Ok(Arc::new(Self {
            hwnd,
            hits,
            thread: Mutex::new(Some(thread)),
        }))
    }

    /// Shows or hides the window.
    pub fn set_visible(&self, visible: bool) {
        self.post(WM_APP_VISIBLE, usize::from(visible));
    }

    /// Switches borderless fullscreen on or off.
    pub fn set_fullscreen(&self, fullscreen: bool) {
        self.post(WM_APP_FULLSCREEN, usize::from(fullscreen));
    }

    /// Replaces the clickable regions (client pixels).
    pub fn set_hit_regions(&self, regions: Vec<(u32, [i32; 4])>) {
        if let Ok(mut g) = self.hits.lock() {
            *g = regions;
        }
    }

    fn post(&self, msg: u32, wparam: usize) {
        // SAFETY: Posting to our own window; a destroyed handle only makes the call fail.
        unsafe {
            let _ = PostMessageW(hwnd(self.hwnd), msg, WPARAM(wparam), LPARAM(0));
        }
    }
}

impl Drop for BenchWindow {
    fn drop(&mut self) {
        self.post(WM_APP_DESTROY, 0);
        if let Some(thread) = self.thread.lock().ok().and_then(|mut g| g.take()) {
            let _ = thread.join();
        }
    }
}

impl HasWindowHandle for BenchWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw = NonZeroIsize::new(self.hwnd).ok_or(HandleError::Unavailable)?;
        let handle = RawWindowHandle::Win32(Win32WindowHandle::new(raw));
        // SAFETY: The window is destroyed only when this `BenchWindow` is dropped, which the
        // borrow prevents for the handle's lifetime.
        Ok(unsafe { WindowHandle::borrow_raw(handle) })
    }
}

/// wgpu needs a display handle beside the window handle; Windows has only one display.
impl HasDisplayHandle for BenchWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut core::ffi::c_void)
}

fn api(api: &'static str) -> impl Fn(windows::core::Error) -> Win32Error {
    move |e| Win32Error::Api {
        api,
        message: e.to_string(),
    }
}

fn create_window(title: &[u16], data: &mut WindowData) -> Result<HWND, Win32Error> {
    // SAFETY: Registers our class and creates a top-level window; `data` is handed to the window
    // procedure through `lpCreateParams` and outlives the window (see `BenchWindow::open`).
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinstance = GetModuleHandleW(None).map_err(api("GetModuleHandleW"))?;
        let class_name = w!("MillivoltColdCurrentWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            // Resource 1 is the icon embedded by the build script; an integer resource ID is
            // passed as a pointer value (MAKEINTRESOURCEW).
            hIcon: LoadIconW(hinstance, PCWSTR(std::ptr::without_provenance(1)))
                .unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: CreateSolidBrush(BACKGROUND),
            lpszClassName: class_name,
            ..Default::default()
        };
        // Returns 0 when the class is already registered, which is fine.
        let _ = RegisterClassExW(&wc);
        let raw: *mut WindowData = data;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            hinstance,
            Some(raw as *const core::ffi::c_void),
        )
        .map_err(api("CreateWindowExW"))?;
        crate::dwm::set_dark_window_frame(hwnd.0 as isize, true);
        Ok(hwnd)
    }
}

/// Puts a new window where Millivolt last had it, or centres it on the nearest monitor.
fn place(window: HWND, initial: &WorkloadWindow) {
    // SAFETY: `window` was just created on this thread; every out-pointer is a valid local.
    unsafe {
        let saved = initial.rect.filter(|r| r[2] > 0 && r[3] > 0);
        let mut placement = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let _ = GetWindowPlacement(window, &mut placement);
        placement.showCmd = SW_HIDE.0 as u32;
        placement.rcNormalPosition = match saved {
            Some(r) => RECT {
                left: r[0],
                top: r[1],
                right: r[0] + r[2],
                bottom: r[1] + r[3],
            },
            None => default_rect(window),
        };
        let _ = SetWindowPlacement(window, &placement);
        // The saved rectangle is in placement (work-area) coordinates, not screen coordinates,
        // so check where the window actually is: off every monitor (one was unplugged), centre
        // it on the nearest one instead.
        if saved.is_some() && MonitorFromWindow(window, MONITOR_DEFAULTTONULL).is_invalid() {
            placement.rcNormalPosition = default_rect(window);
            let _ = SetWindowPlacement(window, &placement);
        }
        if initial.fullscreen {
            set_fullscreen(window, true, false);
        }
        if initial.visible {
            let _ = ShowWindow(window, SW_SHOWNORMAL);
        }
        report_size(window);
        report_placement(window);
    }
}

/// A default-size window centred on the work area of the monitor nearest to `window`.
fn default_rect(window: HWND) -> RECT {
    // SAFETY: `window` is valid; every out-pointer is a valid local.
    unsafe {
        let dpi = GetDpiForWindow(window).max(96);
        let scale = |v: i32| v * dpi as i32 / 96;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: scale(DEFAULT_CLIENT.0),
            bottom: scale(DEFAULT_CLIENT.1),
        };
        let _ = AdjustWindowRectExForDpi(
            &mut rect,
            WS_OVERLAPPEDWINDOW,
            false,
            WINDOW_EX_STYLE::default(),
            dpi,
        );
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: rect.right - rect.left,
                bottom: rect.bottom - rect.top,
            }
        };
        let width = (rect.right - rect.left).min(work.right - work.left);
        let height = (rect.bottom - rect.top).min(work.bottom - work.top);
        let left = work.left + (work.right - work.left - width) / 2;
        let top = work.top + (work.bottom - work.top - height) / 2;
        // Placement coordinates are relative to the work area.
        RECT {
            left: left - info.rcWork.left,
            top: top - info.rcWork.top,
            right: left - info.rcWork.left + width,
            bottom: top - info.rcWork.top + height,
        }
    }
}

fn run_message_loop() {
    let mut msg = MSG::default();
    // SAFETY: Standard message loop on the thread that owns the window.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// # Safety
/// `window` must be a window of this class, on this thread.
unsafe fn data<'a>(window: HWND) -> Option<&'a mut WindowData> {
    // SAFETY: GWLP_USERDATA holds the `WindowData` pointer set in `WM_NCCREATE` (or 0).
    unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *mut WindowData).as_mut() }
}

fn send(window: HWND, event: BenchWindowEvent) {
    // SAFETY: Called from the window procedure on the owning thread.
    if let Some(d) = unsafe { data(window) } {
        let _ = d.events.send(event);
    }
}

fn is_fullscreen(window: HWND) -> bool {
    // SAFETY: Called on the owning thread.
    unsafe { data(window) }.is_some_and(|d| d.fullscreen)
}

/// Borderless fullscreen on the window's monitor, or back to the saved windowed placement.
fn set_fullscreen(window: HWND, on: bool, report: bool) {
    // SAFETY: Called on the owning thread; every out-pointer is a valid local.
    unsafe {
        let Some(d) = data(window) else { return };
        if d.fullscreen == on {
            return;
        }
        let style = GetWindowLongPtrW(window, GWL_STYLE);
        if on {
            let mut placement = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let _ = GetWindowPlacement(window, &mut placement);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            d.restore = Some(placement);
            d.fullscreen = true;
            SetWindowLongPtrW(
                window,
                GWL_STYLE,
                (style & !(WS_OVERLAPPEDWINDOW.0 as isize)) | WS_POPUP.0 as isize,
            );
            let m = info.rcMonitor;
            let _ = SetWindowPos(
                window,
                HWND_TOP,
                m.left,
                m.top,
                m.right - m.left,
                m.bottom - m.top,
                SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
        } else {
            d.fullscreen = false;
            SetWindowLongPtrW(
                window,
                GWL_STYLE,
                (style & !(WS_POPUP.0 as isize)) | WS_OVERLAPPEDWINDOW.0 as isize,
            );
            if let Some(placement) = d.restore.take() {
                let mut placement = placement;
                // Keep the current visibility.
                placement.showCmd =
                    if windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(window).as_bool() {
                        SW_SHOWNORMAL.0 as u32
                    } else {
                        SW_HIDE.0 as u32
                    };
                let _ = SetWindowPlacement(window, &placement);
            }
            let _ = SetWindowPos(
                window,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
        }
    }
    if report {
        report_placement(window);
    }
}

fn report_size(window: HWND) {
    let mut rect = RECT::default();
    // SAFETY: `window` is valid; `rect` is a valid out-pointer.
    let (ok, dpi) = unsafe {
        (
            GetClientRect(window, &mut rect).is_ok(),
            GetDpiForWindow(window).max(96),
        )
    };
    if ok {
        send(
            window,
            BenchWindowEvent::Resized {
                width: (rect.right - rect.left).max(0) as u32,
                height: (rect.bottom - rect.top).max(0) as u32,
                scale: dpi as f32 / 96.0,
            },
        );
    }
}

fn report_placement(window: HWND) {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: Called on the owning thread; `placement` is a valid out-pointer.
    let (visible, normal) = unsafe {
        let visible = windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(window).as_bool();
        let saved = data(window).and_then(|d| d.restore);
        let normal = match saved {
            Some(p) => Some(p.rcNormalPosition),
            None => GetWindowPlacement(window, &mut placement)
                .ok()
                .map(|_| placement.rcNormalPosition),
        };
        (visible, normal)
    };
    send(
        window,
        BenchWindowEvent::Placement(WorkloadWindow {
            layout: Default::default(),
            hide_hud: false,
            visible,
            fullscreen: is_fullscreen(window),
            rect: normal.map(|r| [r.left, r.top, r.right - r.left, r.bottom - r.top]),
        }),
    );
}

fn hit_at(window: HWND, x: i32, y: i32) -> Option<u32> {
    // SAFETY: Called on the owning thread.
    let d = unsafe { data(window) }?;
    let hits = d.hits.lock().ok()?;
    hits.iter()
        .find(|(_, r)| x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
        .map(|(id, _)| *id)
}

fn set_hover(window: HWND, hover: Option<u32>) {
    // SAFETY: Called on the owning thread.
    let Some(d) = (unsafe { data(window) }) else {
        return;
    };
    if d.hover != hover {
        d.hover = hover;
        let _ = d.events.send(BenchWindowEvent::Hover(hover));
    }
}

fn lparam_point(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

unsafe extern "system" fn wnd_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            // SAFETY: `lparam` is the `CREATESTRUCTW` whose `lpCreateParams` is the
            // `WindowData` passed to `CreateWindowExW`, which outlives the window.
            unsafe {
                let create = &*(lparam.0 as *const CREATESTRUCTW);
                SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
                DefWindowProcW(window, msg, wparam, lparam)
            }
        }
        WM_NCDESTROY => {
            // SAFETY: Detaches the data; the window thread frees it after the loop.
            unsafe {
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                DefWindowProcW(window, msg, wparam, lparam)
            }
        }
        WM_CLOSE => {
            // The test carries on in the background.
            // SAFETY: Hiding our own window.
            unsafe {
                let _ = ShowWindow(window, SW_HIDE);
            }
            report_placement(window);
            LRESULT(0)
        }
        WM_APP_VISIBLE => {
            // SAFETY: Showing or hiding our own window.
            unsafe {
                let _ = ShowWindow(
                    window,
                    if wparam.0 != 0 {
                        SW_SHOWNORMAL
                    } else {
                        SW_HIDE
                    },
                );
            }
            report_placement(window);
            LRESULT(0)
        }
        WM_APP_FULLSCREEN => {
            set_fullscreen(window, wparam.0 != 0, true);
            LRESULT(0)
        }
        WM_APP_DESTROY => {
            // SAFETY: Destroying our own window on its thread.
            unsafe {
                let _ = DestroyWindow(window);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: Ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_SIZE => {
            if wparam.0 as u32 == SIZE_MINIMIZED {
                send(
                    window,
                    BenchWindowEvent::Resized {
                        width: 0,
                        height: 0,
                        // SAFETY: `window` is valid.
                        scale: unsafe { GetDpiForWindow(window) }.max(96) as f32 / 96.0,
                    },
                );
            } else {
                report_size(window);
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            report_placement(window);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // SAFETY: `lparam` points to the suggested window rectangle for the new DPI.
            unsafe {
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    window,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOOWNERZORDER,
                );
            }
            report_size(window);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            // SAFETY: `lparam` points to the `MINMAXINFO` to fill in; `window` is valid.
            unsafe {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let dpi = GetDpiForWindow(window).max(96);
                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: MIN_CLIENT.0 * dpi as i32 / 96,
                    bottom: MIN_CLIENT.1 * dpi as i32 / 96,
                };
                let _ = AdjustWindowRectExForDpi(
                    &mut rect,
                    WS_OVERLAPPEDWINDOW,
                    false,
                    WINDOW_EX_STYLE::default(),
                    dpi,
                );
                info.ptMinTrackSize = POINT {
                    x: rect.right - rect.left,
                    y: rect.bottom - rect.top,
                };
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            if lparam.0 & (1 << 30) != 0 {
                return LRESULT(0);
            }
            send(window, BenchWindowEvent::Activity);
            if key == u16::from(b'H') {
                send(window, BenchWindowEvent::CycleHud);
            } else if key == VK_F11.0 {
                set_fullscreen(window, !is_fullscreen(window), true);
            } else if key == VK_ESCAPE.0 && is_fullscreen(window) {
                set_fullscreen(window, false, true);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            send(window, BenchWindowEvent::Activity);
            let (x, y) = lparam_point(lparam);
            // SAFETY: Called on the owning thread; asks for one `WM_MOUSELEAVE`.
            unsafe {
                if let Some(d) = data(window)
                    && !d.tracking
                {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    d.tracking = TrackMouseEvent(&mut track).is_ok();
                }
            }
            set_hover(window, hit_at(window, x, y));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            // SAFETY: Called on the owning thread.
            if let Some(d) = unsafe { data(window) } {
                d.tracking = false;
                d.pressed = None;
            }
            set_hover(window, None);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = lparam_point(lparam);
            let hit = hit_at(window, x, y);
            // SAFETY: Called on the owning thread.
            if let Some(d) = unsafe { data(window) } {
                d.pressed = hit;
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = lparam_point(lparam);
            let hit = hit_at(window, x, y);
            // SAFETY: Called on the owning thread.
            let pressed = unsafe { data(window) }.and_then(|d| d.pressed.take());
            if let Some(id) = hit.filter(|id| pressed == Some(*id)) {
                send(window, BenchWindowEvent::Clicked(id));
            }
            LRESULT(0)
        }
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
            let mut point = POINT::default();
            // SAFETY: Valid out-pointers; `window` is valid.
            let over_button = unsafe {
                GetCursorPos(&mut point).is_ok()
                    && ScreenToClient(window, &mut point).as_bool()
                    && hit_at(window, point.x, point.y).is_some()
            };
            // SAFETY: Loading and setting a system cursor.
            unsafe {
                let cursor = if over_button { IDC_HAND } else { IDC_ARROW };
                if let Ok(c) = LoadCursorW(None, cursor) {
                    SetCursor(c);
                }
            }
            LRESULT(1)
        }
        // SAFETY: Default handling for everything else.
        _ => unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
}
