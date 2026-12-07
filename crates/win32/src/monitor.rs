//! Safe Win32 display monitor enumeration, DPI query, and Dock Mode target selection (§8.A).

use millivolt_shared::MonitorSelection;
use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

/// Physical pixel rectangle in virtual desktop coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }
}

/// Snapshot of an attached display monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorDescriptor {
    pub index: u32,
    pub is_primary: bool,
    pub monitor_rect: ScreenRect,
    pub work_rect: ScreenRect,
    pub dpi: u32,
}

const MONITORINFOF_PRIMARY: u32 = 1;

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    if lparam.0 == 0 {
        return BOOL(0);
    }
    // SAFETY: `lparam` points to the `Vec<MonitorDescriptor>` owned by `enumerate_monitors` for
    // the duration of the synchronous `EnumDisplayMonitors` call.
    let list = unsafe { &mut *(lparam.0 as *mut Vec<MonitorDescriptor>) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `hmonitor` is valid during enumeration and `info.cbSize` is initialized.
    if unsafe { GetMonitorInfoW(hmonitor, &mut info) }.as_bool() {
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        // SAFETY: Valid `hmonitor` and writable out-pointers; fall back to 96 DPI on failure.
        let dpi = if unsafe {
            GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
        } && dpi_x > 0
        {
            dpi_x
        } else {
            96
        };

        let index = list.len() as u32;
        list.push(MonitorDescriptor {
            index,
            is_primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
            monitor_rect: ScreenRect {
                left: info.rcMonitor.left,
                top: info.rcMonitor.top,
                right: info.rcMonitor.right,
                bottom: info.rcMonitor.bottom,
            },
            work_rect: ScreenRect {
                left: info.rcWork.left,
                top: info.rcWork.top,
                right: info.rcWork.right,
                bottom: info.rcWork.bottom,
            },
            dpi,
        });
    }
    BOOL(1)
}

/// Enumerate all attached Windows monitors with deterministic ordering (Primary first, then left-to-right).
pub fn enumerate_monitors() -> Vec<MonitorDescriptor> {
    let mut monitors: Vec<MonitorDescriptor> = Vec::new();
    // SAFETY: `enum_monitor_proc` runs synchronously before `EnumDisplayMonitors` returns,
    // so `&mut monitors` stays valid for the entire callback lifetime.
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_monitor_proc),
            LPARAM((&raw mut monitors) as isize),
        );
    }

    monitors.sort_by_key(|m| (!m.is_primary, m.monitor_rect.left, m.monitor_rect.top));
    for (idx, m) in monitors.iter_mut().enumerate() {
        m.index = idx as u32;
    }
    monitors
}

/// Pure monitor resolution helper (unit-testable without hardware).
///
/// Returns `(selected_monitor, target_rect)` where `Dock` uses `work_rect` (avoids taskbar) on a
/// secondary display (falling back to primary if only 1 monitor exists), while `Primary`/`Index`
/// use `monitor_rect` (covering full borderless game displays).
pub fn resolve_monitor(
    monitors: &[MonitorDescriptor],
    selection: MonitorSelection,
) -> Option<(MonitorDescriptor, ScreenRect)> {
    if monitors.is_empty() {
        return None;
    }
    let primary = monitors
        .iter()
        .copied()
        .find(|m| m.is_primary)
        .unwrap_or(monitors[0]);

    match selection {
        MonitorSelection::Primary => Some((primary, primary.monitor_rect)),
        MonitorSelection::Index { index } => {
            let chosen = monitors
                .iter()
                .copied()
                .find(|m| m.index == index)
                .unwrap_or(primary);
            Some((chosen, chosen.monitor_rect))
        }
        MonitorSelection::Dock { monitor_index } => {
            let chosen = if let Some(idx) = monitor_index {
                monitors
                    .iter()
                    .copied()
                    .find(|m| m.index == idx)
                    .or_else(|| monitors.iter().copied().find(|m| !m.is_primary))
                    .unwrap_or(primary)
            } else {
                monitors
                    .iter()
                    .copied()
                    .find(|m| !m.is_primary)
                    .unwrap_or(primary)
            };
            Some((chosen, chosen.work_rect))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_monitors() -> Vec<MonitorDescriptor> {
        vec![
            MonitorDescriptor {
                index: 0,
                is_primary: true,
                monitor_rect: ScreenRect {
                    left: 0,
                    top: 0,
                    right: 2560,
                    bottom: 1440,
                },
                work_rect: ScreenRect {
                    left: 0,
                    top: 0,
                    right: 2560,
                    bottom: 1392,
                },
                dpi: 120,
            },
            MonitorDescriptor {
                index: 1,
                is_primary: false,
                monitor_rect: ScreenRect {
                    left: 2560,
                    top: 0,
                    right: 4480,
                    bottom: 1080,
                },
                work_rect: ScreenRect {
                    left: 2560,
                    top: 0,
                    right: 4480,
                    bottom: 1040,
                },
                dpi: 96,
            },
        ]
    }

    #[test]
    fn resolves_primary_index_dock_and_hotplug_fallback() {
        let mons = fake_monitors();

        let (m, rect) = resolve_monitor(&mons, MonitorSelection::Primary).unwrap();
        assert_eq!(m.index, 0);
        assert_eq!(rect, mons[0].monitor_rect);

        let (m, rect) = resolve_monitor(
            &mons,
            MonitorSelection::Dock {
                monitor_index: None,
            },
        )
        .unwrap();
        assert_eq!(m.index, 1);
        assert_eq!(rect, mons[1].work_rect);

        // Hot-plug fallback when requested index 5 disappears: falls back to primary.
        let (m, _) = resolve_monitor(&mons, MonitorSelection::Index { index: 5 }).unwrap();
        assert_eq!(m.index, 0);

        // Single-monitor Dock fallback uses primary work area.
        let single = &mons[..1];
        let (m, rect) = resolve_monitor(
            single,
            MonitorSelection::Dock {
                monitor_index: None,
            },
        )
        .unwrap();
        assert_eq!(m.index, 0);
        assert_eq!(rect, mons[0].work_rect);
    }
}
