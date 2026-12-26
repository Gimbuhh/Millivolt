//! Safe global hotkey listener built strictly on Win32 `RegisterHotKey` / `UnregisterHotKey`
//!.
//!
//! Never uses `WH_KEYBOARD_LL`, `WH_MOUSE_LL`, or Raw Input sniffing.

use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};

use millivolt_shared::HotkeySpec;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    RegisterHotKey, UnregisterHotKey, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
};

use crate::Win32Error;

/// A registration request associating a caller-chosen integer ID with a [`HotkeySpec`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub id: i32,
    pub spec: HotkeySpec,
}

/// Per-binding failure returned by [`HotkeyListener::start_partial`] (e.g. another app owns the combo).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyRegistrationFailure {
    pub id: i32,
    pub display: String,
    pub message: String,
}

/// Check whether either Shift key is currently held down in the interactive user session.
/// Used on desktop startup to send `SkipNextAutoApply` (not a low-level hook).
pub fn is_shift_held() -> bool {
    // SAFETY: `GetAsyncKeyState` is a pure read-only Win32 query with no pointer parameters.
    let state = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) };
    (state as u16 & 0x8000) != 0
}

/// Owns a dedicated Win32 message-loop thread that listens for `WM_HOTKEY` notifications.
/// Dropping the listener posts `WM_QUIT` and unregisters every hotkey cleanly.
pub struct HotkeyListener {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
    rx: Receiver<i32>,
}

impl HotkeyListener {
    /// Start a hotkey listener thread and register all `bindings` via `RegisterHotKey`.
    /// Fails immediately if any binding cannot be registered (e.g. conflict with another app).
    pub fn start(bindings: Vec<HotkeyBinding>) -> Result<Self, Win32Error> {
        let (tx_events, rx_events) = mpsc::channel::<i32>();
        let (tx_init, rx_init) = mpsc::channel::<Result<u32, Win32Error>>();

        let join = thread::Builder::new()
            .name("millivolt-hotkeys".into())
            .spawn(move || {
                // SAFETY: `GetCurrentThreadId` has no preconditions.
                let tid = unsafe { GetCurrentThreadId() };

                // Force creation of the thread message queue before calling `RegisterHotKey` or
                // exposing `tid` to the caller for `PostThreadMessageW`.
                let mut msg = MSG::default();
                // SAFETY: Valid `MSG` pointer; `PeekMessageW` with `PM_NOREMOVE` initializes the queue.
                unsafe {
                    let _ = PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_NOREMOVE);
                }

                let mut registered_ids = Vec::with_capacity(bindings.len());
                for binding in &bindings {
                    let mods = to_win32_modifiers(&binding.spec);
                    // SAFETY: Thread-owned hotkey (`HWND(null)`), paired with `UnregisterHotKey`
                    // on thread exit.
                    if let Err(err) = unsafe {
                        RegisterHotKey(HWND::default(), binding.id, mods, binding.spec.vk)
                    } {
                        for id in &registered_ids {
                            // SAFETY: Unregistering IDs registered earlier on this same thread.
                            unsafe {
                                let _ = UnregisterHotKey(HWND::default(), *id);
                            }
                        }
                        let _ = tx_init.send(Err(Win32Error::Api {
                            api: "RegisterHotKey",
                            message: format!(
                                "failed to register '{}' (id={}): {err}",
                                binding.spec.display, binding.id
                            ),
                        }));
                        return;
                    }
                    registered_ids.push(binding.id);
                }

                let _ = tx_init.send(Ok(tid));

                loop {
                    // SAFETY: Blocking `GetMessageW` on this thread's message queue; returns 0 on `WM_QUIT`
                    // and -1 on error.
                    let ret = unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0) };
                    if ret.0 <= 0 {
                        break;
                    }
                    if msg.message == WM_HOTKEY {
                        let id = msg.wParam.0 as i32;
                        if tx_events.send(id).is_err() {
                            break;
                        }
                    }
                }

                for id in registered_ids {
                    // SAFETY: Unregistering IDs registered earlier on this same thread.
                    unsafe {
                        let _ = UnregisterHotKey(HWND::default(), id);
                    }
                }
            })
            .map_err(|e| Win32Error::Api {
                api: "thread::spawn",
                message: e.to_string(),
            })?;

        match rx_init.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                join: Some(join),
                rx: rx_events,
            }),
            Ok(Err(e)) => {
                let _ = join.join();
                Err(e)
            }
            Err(_) => {
                let _ = join.join();
                Err(Win32Error::Api {
                    api: "HotkeyListener::start",
                    message: "hotkey thread terminated during startup".into(),
                })
            }
        }
    }

    /// Start a hotkey listener thread and attempt to register every binding independently.
    /// Non-conflicting bindings remain active while failures are returned with per-binding details
    /// so the Settings UI can highlight exact OS hotkey conflicts.
    pub fn start_partial(
        bindings: Vec<HotkeyBinding>,
    ) -> Result<(Self, Vec<HotkeyRegistrationFailure>), Win32Error> {
        Self::start_partial_with_notify(bindings, None)
    }

    /// Like [`Self::start_partial`], also invoking `on_hotkey(id)` directly from the Win32 message
    /// loop thread whenever `WM_HOTKEY` arrives so callers can wake event-driven loops without
    /// polling.
    pub fn start_partial_with_notify(
        bindings: Vec<HotkeyBinding>,
        on_hotkey: Option<std::sync::Arc<dyn Fn(i32) + Send + Sync>>,
    ) -> Result<(Self, Vec<HotkeyRegistrationFailure>), Win32Error> {
        let (tx_events, rx_events) = mpsc::channel::<i32>();
        let (tx_init, rx_init) = mpsc::channel::<(u32, Vec<HotkeyRegistrationFailure>)>();

        let join = thread::Builder::new()
            .name("millivolt-hotkeys".into())
            .spawn(move || {
                // SAFETY: `GetCurrentThreadId` has no preconditions.
                let tid = unsafe { GetCurrentThreadId() };

                let mut msg = MSG::default();
                // SAFETY: Valid `MSG` pointer; `PeekMessageW` with `PM_NOREMOVE` initializes the queue.
                unsafe {
                    let _ = PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_NOREMOVE);
                }

                let mut registered_ids = Vec::with_capacity(bindings.len());
                let mut failures = Vec::new();
                for binding in &bindings {
                    let mods = to_win32_modifiers(&binding.spec);
                    // SAFETY: Thread-owned hotkey (`HWND(null)`), paired with `UnregisterHotKey`
                    // on thread exit.
                    match unsafe {
                        RegisterHotKey(HWND::default(), binding.id, mods, binding.spec.vk)
                    } {
                        Ok(()) => registered_ids.push(binding.id),
                        Err(_) => failures.push(HotkeyRegistrationFailure {
                            id: binding.id,
                            display: binding.spec.display.clone(),
                            message: format!(
                                "Another app is already using {}. Pick a different shortcut.",
                                binding.spec.display
                            ),
                        }),
                    }
                }

                let _ = tx_init.send((tid, failures));

                loop {
                    // SAFETY: Blocking `GetMessageW` on this thread's message queue; returns 0 on `WM_QUIT`
                    // and -1 on error.
                    let ret = unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0) };
                    if ret.0 <= 0 {
                        break;
                    }
                    if msg.message == WM_HOTKEY {
                        let id = msg.wParam.0 as i32;
                        if let Some(ref notify) = on_hotkey {
                            notify(id);
                        } else if tx_events.send(id).is_err() {
                            break;
                        }
                    }
                }

                for id in registered_ids {
                    // SAFETY: Unregistering IDs registered earlier on this same thread.
                    unsafe {
                        let _ = UnregisterHotKey(HWND::default(), id);
                    }
                }
            })
            .map_err(|e| Win32Error::Api {
                api: "thread::spawn",
                message: e.to_string(),
            })?;

        match rx_init.recv() {
            Ok((thread_id, failures)) => Ok((
                Self {
                    thread_id,
                    join: Some(join),
                    rx: rx_events,
                },
                failures,
            )),
            Err(_) => {
                let _ = join.join();
                Err(Win32Error::Api {
                    api: "HotkeyListener::start_partial",
                    message: "hotkey thread terminated during startup".into(),
                })
            }
        }
    }

    /// Non-blocking drain of the next triggered hotkey ID.
    pub fn try_recv(&self) -> Option<i32> {
        self.rx.try_recv().ok()
    }
}

impl Drop for HotkeyListener {
    fn drop(&mut self) {
        if self.thread_id != 0 {
            // SAFETY: `thread_id` is owned by `self.join` and has an initialized message queue.
            unsafe {
                let _ = PostThreadMessageW(
                    self.thread_id,
                    WM_QUIT,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

fn to_win32_modifiers(spec: &HotkeySpec) -> HOT_KEY_MODIFIERS {
    let mut mods = MOD_NOREPEAT;
    if spec.modifiers.ctrl {
        mods |= MOD_CONTROL;
    }
    if spec.modifiers.shift {
        mods |= MOD_SHIFT;
    }
    if spec.modifiers.alt {
        mods |= MOD_ALT;
    }
    if spec.modifiers.win {
        mods |= MOD_WIN;
    }
    mods
}

/// Resolve a shifted symbol using the calling UI thread's keyboard layout.
pub fn shifted_digit(key: &str) -> Option<char> {
    let mut units = key.encode_utf16();
    let unit = units.next()?;
    if units.next().is_some() {
        return None;
    }
    // SAFETY: VkKeyScanW takes one UTF-16 code unit and no pointers.
    let vk = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW(unit) };
    let digit = vk as u8;
    (vk != -1 && digit.is_ascii_digit()).then_some(char::from(digit))
}
