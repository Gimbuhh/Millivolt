//! Windows file open dialog that lists only one file type.
//!
//! GPUI 0.3's `prompt_for_paths` has no file type filter, so pickers that read one kind of file
//! (profile files and settings backups are `.json`) use `IFileOpenDialog` directly.

use std::path::PathBuf;

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING, PCWSTR};

use crate::Win32Error;

/// Show a modal open dialog over `owner` (a raw `HWND`, or 0 for none) that lists only files
/// matching `pattern` (such as `*.json`) under `type_name`. Returns `None` when the user cancels.
///
/// Blocks until the dialog closes and initialises COM for itself, so call it on a thread of its
/// own: the owner's thread has to keep handling window messages while the dialog is open.
pub fn pick_file(
    owner: isize,
    type_name: &str,
    pattern: &str,
    ok_label: &str,
) -> Result<Option<PathBuf>, Win32Error> {
    let api_error = |api: &'static str, e: windows::core::Error| Win32Error::Api {
        api,
        message: e.message(),
    };
    // SAFETY: COM is initialised and uninitialised on this thread only; every interface pointer
    // is a windows-rs smart pointer dropped before `CoUninitialize`, and the strings the dialog
    // reads outlive the calls that use them.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        if init.is_err() {
            return Err(Win32Error::Api {
                api: "CoInitializeEx",
                message: init.message(),
            });
        }
        let result = (|| -> Result<Option<PathBuf>, Win32Error> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| api_error("CoCreateInstance(FileOpenDialog)", e))?;
            let name = HSTRING::from(type_name);
            let spec = HSTRING::from(pattern);
            dialog
                .SetFileTypes(&[COMDLG_FILTERSPEC {
                    pszName: PCWSTR(name.as_ptr()),
                    pszSpec: PCWSTR(spec.as_ptr()),
                }])
                .map_err(|e| api_error("IFileDialog::SetFileTypes", e))?;
            dialog
                .SetOptions(FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)
                .map_err(|e| api_error("IFileDialog::SetOptions", e))?;
            dialog
                .SetOkButtonLabel(&HSTRING::from(ok_label))
                .map_err(|e| api_error("IFileDialog::SetOkButtonLabel", e))?;
            if let Err(e) = dialog.Show(HWND(owner as *mut _)) {
                if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                    return Ok(None);
                }
                return Err(api_error("IModalWindow::Show", e));
            }
            let item = dialog
                .GetResult()
                .map_err(|e| api_error("IFileDialog::GetResult", e))?;
            let raw = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|e| api_error("IShellItem::GetDisplayName", e))?;
            let path = raw.to_string();
            CoTaskMemFree(Some(raw.0 as *const _));
            let path = path.map_err(|e| Win32Error::Api {
                api: "IShellItem::GetDisplayName",
                message: e.to_string(),
            })?;
            Ok(Some(PathBuf::from(path)))
        })();
        CoUninitialize();
        result
    }
}
