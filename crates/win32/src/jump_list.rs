//! Jump list "Tasks" for `millivolt.exe` (`ICustomDestinationList::AddUserTasks`).
//!
//! The "Reset GPU to Stock" escape lives here instead of a separate Start-menu
//! shortcut: right-clicking Millivolt on the taskbar (pinned or running) shows it, and it starts a
//! fresh `millivolt.exe --reset-to-stock`, so it works even when the app is closed or hung.
//! The list is stored by the shell per user and app identity; committing it again replaces it.

use std::path::Path;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PROPERTYKEY};
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, ShellLink,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PROPVARIANT};

use crate::Win32Error;

/// `PKEY_Title` from `propkey.h`: `{F29F85E0-4FF9-1068-AB91-08002B27B3D9}, 2`. A jump list task's
/// visible label is the link's title property.
const PKEY_TITLE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9),
    pid: 2,
};

/// One entry in the jump list's "Tasks" category. All fields are fixed strings chosen by the
/// app (never user input).
#[derive(Clone, Copy, Debug)]
pub struct JumpTask<'a> {
    pub title: &'a str,
    pub arguments: &'a str,
    pub description: &'a str,
}

/// Replace the calling app's jump list tasks with `tasks`, each launching `exe` with its
/// arguments (an empty slice clears them). Runs on its own short-lived COM (STA) thread so the caller's apartment is untouched.
pub fn set_user_tasks(exe: &Path, tasks: &[JumpTask<'_>]) -> Result<(), Win32Error> {
    let exe = exe.to_path_buf();
    let tasks: Vec<(String, String, String)> = tasks
        .iter()
        .map(|t| {
            (
                t.title.to_string(),
                t.arguments.to_string(),
                t.description.to_string(),
            )
        })
        .collect();
    std::thread::spawn(move || {
        // SAFETY: COM is initialised and uninitialised on this thread only; every interface
        // pointer is a windows-rs smart pointer dropped before `CoUninitialize`.
        unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            if init.is_err() {
                return Err(Win32Error::Api {
                    api: "CoInitializeEx",
                    message: init.message(),
                });
            }
            let result = commit_tasks(&exe, &tasks);
            CoUninitialize();
            result.map_err(|e| Win32Error::Api {
                api: "ICustomDestinationList",
                message: e.message(),
            })
        }
    })
    .join()
    .map_err(|_| Win32Error::Api {
        api: "ICustomDestinationList",
        message: "jump list thread panicked".into(),
    })?
}

/// Delete the calling app's custom jump list from the shell store (`ICustomDestinationList::DeleteList`).
/// Runs on its own short-lived COM (STA) thread so the caller's apartment is untouched.
pub fn delete_user_tasks() -> Result<(), Win32Error> {
    std::thread::spawn(|| {
        // SAFETY: COM is initialised and uninitialised on this thread only; the COM interface
        // pointer is dropped before `CoUninitialize`.
        unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            if init.is_err() {
                return Err(Win32Error::Api {
                    api: "CoInitializeEx",
                    message: init.message(),
                });
            }
            let result = (|| -> windows::core::Result<()> {
                let list: ICustomDestinationList =
                    CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
                list.DeleteList(PCWSTR::null())
            })();
            CoUninitialize();
            result.map_err(|e| Win32Error::Api {
                api: "ICustomDestinationList::DeleteList",
                message: e.message(),
            })
        }
    })
    .join()
    .map_err(|_| Win32Error::Api {
        api: "ICustomDestinationList::DeleteList",
        message: "jump list thread panicked".into(),
    })?
}

/// SAFETY: caller has initialised COM (STA) on the current thread.
unsafe fn commit_tasks(
    exe: &Path,
    tasks: &[(String, String, String)],
) -> windows::core::Result<()> {
    // SAFETY: plain COM calls on interfaces created here; arguments are owned HSTRING/PROPVARIANT
    // values that outlive each call.
    unsafe {
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        let mut min_slots = 0u32;
        let _removed: IObjectArray = list.BeginList(&mut min_slots)?;
        let build = || -> windows::core::Result<()> {
            let collection: IObjectCollection =
                CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
            let exe_w = HSTRING::from(exe);
            for (title, arguments, description) in tasks {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                link.SetPath(&exe_w)?;
                link.SetArguments(&HSTRING::from(arguments.as_str()))?;
                link.SetDescription(&HSTRING::from(description.as_str()))?;
                link.SetIconLocation(&exe_w, 0)?;
                let store: IPropertyStore = link.cast()?;
                store.SetValue(&PKEY_TITLE, &PROPVARIANT::from(title.as_str()))?;
                store.Commit()?;
                collection.AddObject(&link)?;
            }
            // `AddUserTasks` rejects an empty collection (E_INVALIDARG); an empty list is
            // committed as-is, which clears the tasks.
            if !tasks.is_empty() {
                let array: IObjectArray = collection.cast()?;
                list.AddUserTasks(&array)?;
            }
            list.CommitList()
        };
        let result = build();
        if result.is_err() {
            let _ = list.AbortList();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live shell check (run by hand): commits a task list for the test executable, then confirms
    /// the shell stored it under `%APPDATA%\Microsoft\Windows\Recent\CustomDestinations`.
    #[test]
    #[ignore = "writes the current user's jump list store; run manually"]
    fn live_jump_list_task_is_stored_by_the_shell() {
        let exe = std::env::current_exe().unwrap();
        let marker = "--millivolt-jump-list-live-test";
        let started = std::time::SystemTime::now();
        set_user_tasks(
            &exe,
            &[JumpTask {
                title: "Reset GPU to Stock",
                arguments: marker,
                description: "live test",
            }],
        )
        .unwrap();
        let dir = std::path::PathBuf::from(std::env::var("APPDATA").unwrap())
            .join(r"Microsoft\Windows\Recent\CustomDestinations");
        let needle: Vec<u8> = marker.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let found = std::fs::read_dir(&dir).unwrap().flatten().any(|e| {
            let fresh = e
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t >= started - std::time::Duration::from_secs(2));
            fresh
                && std::fs::read(e.path())
                    .is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_slice()))
        });
        assert!(
            found,
            "no fresh jump list file in {} mentions the task",
            dir.display()
        );
        // Leave no jump list file behind for the test binary.
        delete_user_tasks().unwrap();
    }
}
