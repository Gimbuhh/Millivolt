//! Windows Service Control Manager (SCM) lifecycle wrapper .
//!
//! Translates SCM control codes (`STOP`, `PRESHUTDOWN`, `SHUTDOWN`, `SESSIONCHANGE`, `POWEREVENT`)
//! into typed [`ServiceControlEvent`] messages.

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock, mpsc};

use windows::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_POWEREVENT, SERVICE_ACCEPT_PRESHUTDOWN,
    SERVICE_ACCEPT_SESSIONCHANGE, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_POWEREVENT, SERVICE_CONTROL_PRESHUTDOWN,
    SERVICE_CONTROL_SESSIONCHANGE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows::Win32::UI::WindowsAndMessaging::{PBT_APMRESUMEAUTOMATIC, WTS_SESSION_LOGON};
use windows::core::{PCWSTR, PWSTR};

use crate::{Win32Error, to_wide_str};

/// Typed SCM control events delivered to the service main loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceControlEvent {
    Stop,
    PreShutdown,
    Shutdown,
    /// `WTS_SESSION_LOGON` with the session that signed in (`None` if Windows gave none).
    SessionLogon {
        session_id: Option<u32>,
    },
    PowerResumeAutomatic,
}

/// Layout of `WTSSESSION_NOTIFICATION`, the event data of `SERVICE_CONTROL_SESSIONCHANGE`.
#[repr(C)]
struct SessionNotification {
    cb_size: u32,
    session_id: u32,
}

/// Handle allowing the service runner to report SCM state transitions.
#[derive(Clone, Copy)]
pub struct ServiceStatusHandle {
    raw: isize,
}

impl ServiceStatusHandle {
    pub fn set_running(&self) {
        self.set_state(
            SERVICE_RUNNING,
            SERVICE_ACCEPT_STOP
                | SERVICE_ACCEPT_PRESHUTDOWN
                | SERVICE_ACCEPT_SHUTDOWN
                | SERVICE_ACCEPT_SESSIONCHANGE
                | SERVICE_ACCEPT_POWEREVENT,
            0,
            0,
        );
    }

    pub fn set_stop_pending(&self, wait_hint_ms: u32) {
        self.set_state(SERVICE_STOP_PENDING, 0, 0, wait_hint_ms);
    }

    pub fn set_stopped(&self, exit_code: u32) {
        self.set_state(SERVICE_STOPPED, 0, exit_code, 0);
    }

    fn set_state(
        &self,
        state: SERVICE_STATUS_CURRENT_STATE,
        controls_accepted: u32,
        exit_code: u32,
        wait_hint_ms: u32,
    ) {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: controls_accepted,
            dwWin32ExitCode: exit_code,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: 0,
            dwWaitHint: wait_hint_ms,
        };
        // SAFETY: `self.raw` was obtained from `RegisterServiceCtrlHandlerExW`.
        unsafe {
            let _ = SetServiceStatus(SERVICE_STATUS_HANDLE(self.raw as *mut c_void), &status);
        }
    }
}

type ServiceMainFn =
    Box<dyn FnOnce(ServiceStatusHandle, mpsc::Receiver<ServiceControlEvent>) + Send + 'static>;

struct DispatchState {
    service_name: String,
    main_fn: Mutex<Option<ServiceMainFn>>,
    event_tx: Mutex<Option<mpsc::Sender<ServiceControlEvent>>>,
}

static DISPATCH_STATE: OnceLock<DispatchState> = OnceLock::new();

// SAFETY: Called by SCM on its control-dispatcher thread. Only reads static `DISPATCH_STATE`
// and sends an event on a thread-safe `mpsc::Sender`.
unsafe extern "system" fn ctrl_handler_ex(
    control: u32,
    event_type: u32,
    event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    let Some(state) = DISPATCH_STATE.get() else {
        return NO_ERROR.0;
    };

    let event = match control {
        SERVICE_CONTROL_STOP => Some(ServiceControlEvent::Stop),
        SERVICE_CONTROL_PRESHUTDOWN => Some(ServiceControlEvent::PreShutdown),
        SERVICE_CONTROL_SHUTDOWN => Some(ServiceControlEvent::Shutdown),
        SERVICE_CONTROL_SESSIONCHANGE if event_type == WTS_SESSION_LOGON => {
            let session_id = if event_data.is_null() {
                None
            } else {
                // SAFETY: for SERVICE_CONTROL_SESSIONCHANGE the SCM passes a pointer to a
                // WTSSESSION_NOTIFICATION that is valid for the duration of this call; it is
                // read once, unaligned-safe, after checking its declared size.
                let n =
                    unsafe { std::ptr::read_unaligned(event_data as *const SessionNotification) };
                (n.cb_size as usize >= std::mem::size_of::<SessionNotification>())
                    .then_some(n.session_id)
            };
            Some(ServiceControlEvent::SessionLogon { session_id })
        }
        SERVICE_CONTROL_POWEREVENT if event_type == PBT_APMRESUMEAUTOMATIC => {
            Some(ServiceControlEvent::PowerResumeAutomatic)
        }
        SERVICE_CONTROL_SESSIONCHANGE
        | SERVICE_CONTROL_POWEREVENT
        | SERVICE_CONTROL_INTERROGATE => {
            return NO_ERROR.0;
        }
        _ => return ERROR_CALL_NOT_IMPLEMENTED.0,
    };

    if let Some(ev) = event
        && let Ok(guard) = state.event_tx.lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.send(ev);
    }

    NO_ERROR.0
}

// SAFETY: SCM entry point registered in `SERVICE_TABLE_ENTRYW`.
unsafe extern "system" fn service_main_trampoline(_argc: u32, _argv: *mut PWSTR) {
    let Some(state) = DISPATCH_STATE.get() else {
        return;
    };

    let wide_name = to_wide_str(&state.service_name);
    let (tx, rx) = mpsc::channel();
    if let Ok(mut guard) = state.event_tx.lock() {
        *guard = Some(tx);
    }

    // SAFETY: `wide_name` is null-terminated; `ctrl_handler_ex` has the exact SCM signature.
    let handle = match unsafe {
        RegisterServiceCtrlHandlerExW(PCWSTR(wide_name.as_ptr()), Some(ctrl_handler_ex), None)
    } {
        Ok(h) => ServiceStatusHandle { raw: h.0 as isize },
        Err(_) => return,
    };

    handle.set_state(SERVICE_START_PENDING, 0, 0, 5_000);

    let main_fn = state.main_fn.lock().ok().and_then(|mut g| g.take());
    if let Some(f) = main_fn {
        f(handle, rx);
    }

    handle.set_stopped(0);
}

/// Start the Windows Service Control Dispatcher (blocks until the service stops).
pub fn run_windows_service<F>(service_name: &str, main_fn: F) -> Result<(), Win32Error>
where
    F: FnOnce(ServiceStatusHandle, mpsc::Receiver<ServiceControlEvent>) + Send + 'static,
{
    let _ = DISPATCH_STATE.set(DispatchState {
        service_name: service_name.to_string(),
        main_fn: Mutex::new(Some(Box::new(main_fn))),
        event_tx: Mutex::new(None),
    });

    let mut wide_name = to_wide_str(service_name);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(wide_name.as_mut_ptr()),
            lpServiceProc: Some(service_main_trampoline),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];

    // SAFETY: `table` is null-terminated and `wide_name` lives for the entire blocking call.
    unsafe {
        StartServiceCtrlDispatcherW(table.as_ptr()).map_err(|e| Win32Error::Api {
            api: "StartServiceCtrlDispatcherW",
            message: e.to_string(),
        })
    }
}
