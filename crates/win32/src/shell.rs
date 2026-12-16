//! Elevated launch of a verified installer (`ShellExecuteExW` with the `runas` verb).
//!
//! Used only by the desktop app to start the Millivolt installer that `hw-service` downloaded and
//! verified into protected storage. The desktop itself never runs elevated; UAC
//! asks the user.

use std::path::Path;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

use crate::{Win32Error, to_wide_null, to_wide_str};

/// Start `exe` elevated with fixed `args` (no user input is interpolated). Returns once the
/// process has been created; `Err` includes the user declining UAC (`ERROR_CANCELLED`).
pub fn launch_elevated(exe: &Path, args: &str) -> Result<(), Win32Error> {
    let verb = to_wide_str("runas");
    let file = to_wide_null(exe.as_os_str());
    let params = to_wide_str(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every string pointer refers to a live, NUL-terminated UTF-16 buffer that outlives
    // the call, and `info.cbSize` matches the struct passed.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| Win32Error::Api {
        api: "ShellExecuteExW",
        message: e.to_string(),
    })?;
    if !info.hProcess.is_invalid() {
        // SAFETY: `hProcess` was returned to us because of SEE_MASK_NOCLOSEPROCESS; we own it.
        unsafe {
            let _ = CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

/// Open `file` with the program Windows associates with its type (the `open` verb), as a
/// double-click in Explorer would. Used for the Stream Deck plugin package bundled with
/// Millivolt; the path is Millivolt's own, never one received from outside.
pub fn open_with_associated_app(file: &Path) -> Result<(), Win32Error> {
    let verb = to_wide_str("open");
    let path = to_wide_null(file.as_os_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(path.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every string pointer refers to a live, NUL-terminated UTF-16 buffer that outlives
    // the call, and `info.cbSize` matches the struct passed.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| Win32Error::Api {
        api: "ShellExecuteExW",
        message: e.to_string(),
    })
}

/// The program Windows opens files with the `extension` (".streamDeckPlugin") with, if any
/// (`AssocQueryStringW`, `ASSOCSTR_EXECUTABLE`).
pub fn associated_executable(extension: &str) -> Option<std::path::PathBuf> {
    use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
    use windows::core::PWSTR;

    let ext = to_wide_str(extension);
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `ext` is NUL-terminated; `buf` holds `len` UTF-16 units and outlives the call.
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            PCWSTR(ext.as_ptr()),
            PCWSTR::null(),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    if hr.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]);
    (!s.trim().is_empty()).then(|| std::path::PathBuf::from(s.trim()))
}

/// Icon of a [`message_box`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKind {
    Info,
    Error,
}

/// Show a modal, ownerless message box (brought to the foreground) and wait for OK. Used by
/// one-shot command-line entry points such as `millivolt.exe --reset-to-stock`, which have no
/// window or console of their own in release builds.
pub fn message_box(title: &str, text: &str, kind: MessageKind) {
    use windows::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MessageBoxW,
    };
    let icon = match kind {
        MessageKind::Info => MB_ICONINFORMATION,
        MessageKind::Error => MB_ICONERROR,
    };
    // SAFETY: both strings are NUL-terminated HSTRINGs that outlive the (synchronous) call.
    unsafe {
        MessageBoxW(
            None,
            &windows::core::HSTRING::from(text),
            &windows::core::HSTRING::from(title),
            MB_OK | icon | MB_SETFOREGROUND,
        );
    }
}
