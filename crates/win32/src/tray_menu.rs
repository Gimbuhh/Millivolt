//! Notification-area (system tray) context menu shown from a window that can actually take
//! the foreground.
//!
//! Why this exists: the tray library's built-in menu is owned by a hidden window created with
//! `WS_EX_NOACTIVATE`, so its `SetForegroundWindow` call does not make Millivolt the foreground
//! app. When a borderless-fullscreen game is running and the user opens the taskbar, the
//! taskbar keeps the foreground and stays above the menu, hiding its bottom items. Shell
//! guidance for notification-icon menus is: make your own window foreground, call
//! `TrackPopupMenu(Ex)`, then post `WM_NULL`. That is what [`show_tray_context_menu`] does, with
//! an ordinary (activatable) hidden tool window.
//!
//! Windows can still refuse the foreground switch (for example while a game holds the
//! foreground), and then the taskbar draws over the menu. So the menu is also anchored to the
//! edge of the monitor's work area instead of the cursor ([`menu_anchor`]): it opens next to
//! the taskbar, never on top of it, whichever window ends up in front.
//!
//! Header: [`TrayMenuEntry::AppHeader`] shows the app icon (resource ID 1, the same icon GPUI
//! uses for the window) next to a bold label, like other apps' tray menus. It is the menu's
//! default item.
//!
//! Dark menu: Win32 has no documented switch for dark popup menus. [`enable_dark_menus`] uses
//! the uxtheme ordinals Windows' own apps and Windows Terminal/Notepad++ use.
//! If they are missing, the menu silently stays light.

use std::sync::OnceLock;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetMonitorInfoW, HBITMAP, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, SelectObject,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DI_NORMAL, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DrawIconEx, GetCursorPos, GetSystemMetrics, HICON, HMENU,
    IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MENUITEMINFOW, MF_CHECKED, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, MIIM_BITMAP, PostMessageW, RegisterClassW, SM_CXSMICON, SM_MENUDROPALIGNMENT,
    SetForegroundWindow, SetMenuDefaultItem, SetMenuItemInfoW, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TPM_TOPALIGN, TRACK_POPUP_MENU_FLAGS,
    TrackPopupMenuEx, WM_NULL, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCSTR, PCWSTR, w};

use crate::{Win32Error, to_wide_str};

/// One entry of a tray context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayMenuEntry {
    /// A clickable (or greyed-out) item. `id` must be non-zero; it is returned when chosen.
    Item {
        id: u32,
        label: String,
        enabled: bool,
    },
    /// The app's own entry at the top: app icon + bold label; it is the default item.
    AppHeader {
        id: u32,
        label: String,
    },
    /// An item with a check mark when `checked` (e.g. the profile in use).
    Check {
        id: u32,
        label: String,
        checked: bool,
        enabled: bool,
    },
    Separator,
}

/// Resource ID of the application icon embedded in the executable.
const APP_ICON_RESOURCE_ID: usize = 1;

const CLASS_NAME: PCWSTR = w!("MillivoltTrayMenuOwner");

unsafe extern "system" fn owner_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Forwarding unmodified arguments to the default window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn ensure_class_registered() -> Result<(), Win32Error> {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    let ok = *REGISTERED.get_or_init(|| {
        // SAFETY: `GetModuleHandleW(None)` returns this module; the class struct only references
        // a static wide string and a static `extern "system"` function.
        unsafe {
            let Ok(hinstance) = GetModuleHandleW(None) else {
                return false;
            };
            let class = WNDCLASSW {
                lpfnWndProc: Some(owner_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            RegisterClassW(&class) != 0
        }
    });
    if ok {
        Ok(())
    } else {
        Err(Win32Error::Api {
            api: "RegisterClassW(MillivoltTrayMenuOwner)",
            message: "window class registration failed".into(),
        })
    }
}

/// `PreferredAppMode::ForceDark` for uxtheme ordinal 135 (Windows 10 1903+).
const PREFERRED_APP_MODE_FORCE_DARK: i32 = 2;

/// Switch this process's Win32 popup menus to the dark theme, once.
///
/// Millivolt's UI is dark-only, so menus are forced dark rather than following the system
/// app-mode setting. Uses `uxtheme.dll` ordinal 135 (`SetPreferredAppMode`) and 136
/// (`FlushMenuThemes`), which are exported by ordinal only and not documented. Returns
/// whether both were found and called.
pub fn enable_dark_menus() -> bool {
    static DONE: OnceLock<bool> = OnceLock::new();
    *DONE.get_or_init(|| {
        // SAFETY: uxtheme.dll is loaded from System32 only and never freed (the process keeps
        // using it for theming). The ordinals are resolved with `GetProcAddress`; their
        // signatures (`int SetPreferredAppMode(int)`, `void FlushMenuThemes(void)`) are those
        // Windows has shipped since 1903, the oldest build in scope being 10 22H2.
        unsafe {
            let Ok(uxtheme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            else {
                return false;
            };
            // An ordinal is passed as a PCSTR whose pointer value is the ordinal (MAKEINTRESOURCEA).
            let set_mode = GetProcAddress(uxtheme, PCSTR(135usize as *const u8));
            let flush = GetProcAddress(uxtheme, PCSTR(136usize as *const u8));
            let (Some(set_mode), Some(flush)) = (set_mode, flush) else {
                return false;
            };
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            set_mode(PREFERRED_APP_MODE_FORCE_DARK);
            flush();
            true
        }
    })
}

/// Show `entries` as a context menu at the cursor and block until it closes.
///
/// Returns the chosen item's `id`, or `None` if the menu was dismissed. Must be called on a
/// thread that may own windows (the menu runs its own modal message loop on this thread).
pub fn show_tray_context_menu(entries: &[TrayMenuEntry]) -> Result<Option<u32>, Win32Error> {
    ensure_class_registered()?;
    enable_dark_menus();

    // SAFETY: All handles created here are destroyed before returning; `owner` is a window
    // owned by this thread.
    unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| Win32Error::Api {
            api: "GetModuleHandleW",
            message: e.to_string(),
        })?;
        // Plain hidden tool window: no WS_EX_NOACTIVATE, so SetForegroundWindow succeeds.
        let owner = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
        .map_err(|e| Win32Error::Api {
            api: "CreateWindowExW(tray menu owner)",
            message: e.to_string(),
        })?;

        let menu = match CreatePopupMenu() {
            Ok(m) => m,
            Err(e) => {
                let _ = DestroyWindow(owner);
                return Err(Win32Error::Api {
                    api: "CreatePopupMenu",
                    message: e.to_string(),
                });
            }
        };

        // Small-icon size for the menu's monitor DPI (16 px at 100 %).
        let icon_px = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(owner).max(96));
        let mut header_bitmap: Option<HBITMAP> = None;

        append_entries(menu, entries, icon_px, &mut header_bitmap);

        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            Some(info.rcWork)
        } else {
            None
        };
        let anchor = menu_anchor(cursor, work, GetSystemMetrics(SM_MENUDROPALIGNMENT) != 0);

        let _ = SetForegroundWindow(owner);
        let chosen = TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON | anchor.flags).0,
            anchor.x,
            anchor.y,
            owner,
            None,
        );
        // Shell guidance: post a benign message so the task switch completes correctly.
        let _ = PostMessageW(owner, WM_NULL, WPARAM(0), LPARAM(0));

        let _ = DestroyMenu(menu);
        let _ = DestroyWindow(owner);
        if let Some(bitmap) = header_bitmap {
            let _ = DeleteObject(bitmap);
        }

        let id = chosen.0 as u32;
        Ok((id != 0).then_some(id))
    }
}

/// Where the menu opens: its anchor point and alignment flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MenuAnchor {
    x: i32,
    y: i32,
    flags: TRACK_POPUP_MENU_FLAGS,
}

/// Anchor the menu at the cursor, moved onto the edge of the monitor's work area when the
/// cursor is on the taskbar, so the menu opens next to the taskbar instead of over it.
///
/// Bottom taskbar: the menu's bottom sits on the taskbar's top edge. Top taskbar: its top
/// sits on the taskbar's bottom edge. Left or right taskbar: its side sits on the taskbar's
/// inner edge. `right_drop` is the system's `SM_MENUDROPALIGNMENT` (right-to-left setups).
fn menu_anchor(cursor: POINT, work: Option<RECT>, right_drop: bool) -> MenuAnchor {
    let default_h = if right_drop {
        TPM_RIGHTALIGN
    } else {
        TPM_LEFTALIGN
    };
    let Some(work) = work.filter(|w| w.right > w.left && w.bottom > w.top) else {
        return MenuAnchor {
            x: cursor.x,
            y: cursor.y,
            flags: TPM_BOTTOMALIGN | default_h,
        };
    };
    let (y, vertical) = if cursor.y < work.top {
        (work.top, TPM_TOPALIGN)
    } else {
        (cursor.y.min(work.bottom), TPM_BOTTOMALIGN)
    };
    let (x, horizontal) = if cursor.x < work.left {
        (work.left, TPM_LEFTALIGN)
    } else if cursor.x >= work.right {
        (work.right, TPM_RIGHTALIGN)
    } else {
        (cursor.x, default_h)
    };
    MenuAnchor {
        x,
        y,
        flags: vertical | horizontal,
    }
}

/// Append `entries` to `menu`.
///
/// # Safety
/// `menu` must be a live popup menu. A created bitmap is stored in `header_bitmap` and must be
/// deleted by the caller after the menu is destroyed.
unsafe fn append_entries(
    menu: HMENU,
    entries: &[TrayMenuEntry],
    icon_px: i32,
    header_bitmap: &mut Option<HBITMAP>,
) {
    let grayed = |enabled: bool| {
        if enabled {
            MF_STRING
        } else {
            MF_STRING | MF_GRAYED
        }
    };
    for entry in entries {
        // SAFETY: `AppendMenuW` copies the label text, so each buffer only has to outlive its
        // call.
        unsafe {
            match entry {
                TrayMenuEntry::AppHeader { id, label } => {
                    let text = to_wide_str(label);
                    if AppendMenuW(menu, MF_STRING, *id as usize, PCWSTR(text.as_ptr())).is_ok() {
                        if header_bitmap.is_none() {
                            *header_bitmap = app_icon_bitmap(icon_px);
                        }
                        if let Some(bitmap) = *header_bitmap {
                            set_item_bitmap(menu, *id, bitmap);
                        }
                        let _ = SetMenuDefaultItem(menu, *id, 0);
                    }
                }
                TrayMenuEntry::Item { id, label, enabled } => {
                    let text = to_wide_str(label);
                    let _ =
                        AppendMenuW(menu, grayed(*enabled), *id as usize, PCWSTR(text.as_ptr()));
                }
                TrayMenuEntry::Check {
                    id,
                    label,
                    checked,
                    enabled,
                } => {
                    let text = to_wide_str(label);
                    let flags = if *checked {
                        grayed(*enabled) | MF_CHECKED
                    } else {
                        grayed(*enabled)
                    };
                    let _ = AppendMenuW(menu, flags, *id as usize, PCWSTR(text.as_ptr()));
                }
                TrayMenuEntry::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
            }
        }
    }
}

/// Attach `bitmap` as the icon of menu item `id`.
///
/// # Safety
/// `menu` must be a live menu handle and `bitmap` must outlive the menu.
unsafe fn set_item_bitmap(menu: HMENU, id: u32, bitmap: HBITMAP) {
    let info = MENUITEMINFOW {
        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_BITMAP,
        hbmpItem: bitmap,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised with its size; the caller guarantees the handles.
    let _ = unsafe { SetMenuItemInfoW(menu, id, false, &info) };
}

/// The embedded app icon as a `size`×`size` 32-bit premultiplied-alpha bitmap, the format menus
/// need to draw an item icon with transparency. `None` if the resource can't be loaded.
fn app_icon_bitmap(size: i32) -> Option<HBITMAP> {
    // SAFETY: Every GDI object created here is either returned to the caller (the bitmap) or
    // released before returning; `bits` is only written by GDI.
    unsafe {
        let hinstance = GetModuleHandleW(None).ok()?;
        let icon = LoadImageW(
            HINSTANCE::from(hinstance),
            PCWSTR(APP_ICON_RESOURCE_ID as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
        .ok()?;
        let icon = HICON(icon.0);

        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok();
        if let Some(bitmap) = bitmap {
            // Drawing an alpha icon onto the zeroed (fully transparent) DIB leaves premultiplied
            // BGRA with the icon's alpha in it.
            let previous = SelectObject(dc, bitmap);
            let _ = DrawIconEx(dc, 0, 0, icon, size, size, 0, None, DI_NORMAL);
            SelectObject(dc, previous);
        }
        let _ = DeleteDC(dc);
        let _ = DestroyIcon(icon);
        bitmap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 1920×1080 monitor; a 48 px taskbar on each side in turn.
    const MON: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    fn work(left: i32, top: i32, right: i32, bottom: i32) -> Option<RECT> {
        Some(RECT {
            left,
            top,
            right,
            bottom,
        })
    }

    fn at(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    #[test]
    fn the_menu_opens_next_to_the_taskbar_never_over_it() {
        // Bottom taskbar: the cursor is on it, the menu's bottom sits on its top edge.
        let a = menu_anchor(at(1700, 1060), work(0, 0, 1920, 1032), false);
        assert_eq!((a.x, a.y), (1700, 1032));
        assert_eq!(a.flags, TPM_BOTTOMALIGN | TPM_LEFTALIGN);

        // Top taskbar: the menu hangs below it.
        let a = menu_anchor(at(1700, 20), work(0, 48, 1920, 1080), false);
        assert_eq!((a.x, a.y), (1700, 48));
        assert_eq!(a.flags, TPM_TOPALIGN | TPM_LEFTALIGN);

        // Right taskbar: the menu's right side sits on its inner edge.
        let a = menu_anchor(at(1900, 900), work(0, 0, 1872, 1080), false);
        assert_eq!((a.x, a.y), (1872, 900));
        assert_eq!(a.flags, TPM_BOTTOMALIGN | TPM_RIGHTALIGN);

        // Left taskbar: the menu's left side sits on its inner edge.
        let a = menu_anchor(at(20, 900), work(48, 0, 1920, 1080), false);
        assert_eq!((a.x, a.y), (48, 900));
        assert_eq!(a.flags, TPM_BOTTOMALIGN | TPM_LEFTALIGN);
    }

    #[test]
    fn the_cursor_is_used_as_is_inside_the_work_area_or_without_one() {
        let a = menu_anchor(at(800, 600), Some(MON), true);
        assert_eq!((a.x, a.y), (800, 600));
        assert_eq!(a.flags, TPM_BOTTOMALIGN | TPM_RIGHTALIGN);
        let a = menu_anchor(at(1700, 1060), None, false);
        assert_eq!((a.x, a.y), (1700, 1060));
        let empty = RECT::default();
        assert_eq!(menu_anchor(at(5, 5), Some(empty), false).y, 5);
    }
}
