//! Windows open and save dialogs that list only one file type.
//!
//! GPUI 0.3's `prompt_for_paths` and `prompt_for_new_path` have no file type filter, so the
//! pickers for one kind of file (profile files, settings backups and benchmark exports are
//! `.json`) use `IFileOpenDialog` and `IFileSaveDialog` directly.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
    FOS_PATHMUSTEXIST, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog,
    IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING, Interface, PCWSTR};

use crate::Win32Error;

fn api_error(api: &'static str, e: windows::core::Error) -> Win32Error {
    Win32Error::Api {
        api,
        message: e.message(),
    }
}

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
    with_com(|| {
        // SAFETY: called with COM initialised on this thread (see `with_com`).
        let dialog: IFileOpenDialog = unsafe {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| api_error("CoCreateInstance(FileOpenDialog)", e))?
        };
        show(
            owner,
            &dialog.cast().map_err(|e| api_error("IFileDialog", e))?,
            type_name,
            pattern,
            ok_label,
            FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM,
        )
    })
}

/// Show a modal save dialog over `owner` that lists only files matching `pattern` (such as
/// `*.json`), starts in `folder` with `file_name` filled in, adds `extension` (without the dot)
/// when the user types a name without one, and asks before replacing an existing file. Returns
/// `None` when the user cancels. Call it on a thread of its own, as [`pick_file`].
pub fn save_file(
    owner: isize,
    type_name: &str,
    pattern: &str,
    extension: &str,
    folder: &Path,
    file_name: &str,
    ok_label: &str,
) -> Result<Option<PathBuf>, Win32Error> {
    with_com(|| {
        // SAFETY: called with COM initialised on this thread (see `with_com`); the strings the
        // dialog reads outlive the calls that use them.
        unsafe {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| api_error("CoCreateInstance(FileSaveDialog)", e))?;
            dialog
                .SetDefaultExtension(&HSTRING::from(extension))
                .map_err(|e| api_error("IFileDialog::SetDefaultExtension", e))?;
            dialog
                .SetFileName(&HSTRING::from(file_name))
                .map_err(|e| api_error("IFileDialog::SetFileName", e))?;
            // A missing folder only means the dialog opens where it last was.
            if let Ok(item) = SHCreateItemFromParsingName::<_, Option<&IBindCtx>, IShellItem>(
                &HSTRING::from(folder.as_os_str()),
                None,
            ) {
                let _ = dialog.SetFolder(&item);
            }
            show(
                owner,
                &dialog.cast().map_err(|e| api_error("IFileDialog", e))?,
                type_name,
                pattern,
                ok_label,
                FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM,
            )
        }
    })
}

/// Runs `f` with COM initialised on this thread and uninitialises it afterwards. Every
/// interface pointer `f` creates is a windows-rs smart pointer dropped before it returns.
fn with_com(
    f: impl FnOnce() -> Result<Option<PathBuf>, Win32Error>,
) -> Result<Option<PathBuf>, Win32Error> {
    // SAFETY: COM is initialised and uninitialised on this thread only, around `f`.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        if init.is_err() {
            return Err(Win32Error::Api {
                api: "CoInitializeEx",
                message: init.message(),
            });
        }
        let result = f();
        CoUninitialize();
        result
    }
}

/// Sets the file type, options and button label, shows the dialog and reads the chosen path.
fn show(
    owner: isize,
    dialog: &IFileDialog,
    type_name: &str,
    pattern: &str,
    ok_label: &str,
    options: FILEOPENDIALOGOPTIONS,
) -> Result<Option<PathBuf>, Win32Error> {
    // SAFETY: COM is initialised on this thread by the caller; the strings the dialog reads
    // outlive the calls that use them, and the returned path buffer is freed once copied.
    unsafe {
        let name = HSTRING::from(type_name);
        let spec = HSTRING::from(pattern);
        dialog
            .SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: PCWSTR(spec.as_ptr()),
            }])
            .map_err(|e| api_error("IFileDialog::SetFileTypes", e))?;
        // Added to the defaults, which keep the process's working folder unchanged.
        let defaults = dialog
            .GetOptions()
            .map_err(|e| api_error("IFileDialog::GetOptions", e))?;
        dialog
            .SetOptions(defaults | options)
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
    }
}
