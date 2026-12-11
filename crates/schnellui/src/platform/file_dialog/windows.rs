//! The shell's `IFileOpenDialog` and `IFileSaveDialog`.

use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem,
    SHCreateItemFromParsingName, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
    SIGDN_FILESYSPATH,
};

use super::{Done, Kind, Request};

pub(super) fn show(request: Request, done: Done) -> bool {
    std::thread::Builder::new()
        .name("schnellui-file-dialog".into())
        .spawn(move || {
            // SAFETY: called once on this new thread, before any COM use.
            let initialized =
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
                    .is_ok();
            // Cancelling is an error result too, and both mean no paths.
            let paths = if initialized {
                run(&request).unwrap_or_default()
            } else {
                Vec::new()
            };
            if initialized {
                // SAFETY: pairs with the successful `CoInitializeEx` above.
                // `run` has released every interface it created by now.
                unsafe { CoUninitialize() };
            }
            done(paths);
        })
        .is_ok()
}

/// A NUL-terminated UTF-16 copy of `s`.
fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

fn run(req: &Request) -> windows::core::Result<Vec<PathBuf>> {
    let kind = req.kind();
    // SAFETY: each COM call below passes interface pointers it owns and
    // NUL-terminated strings (`wide`) that outlive the call. `names` and
    // `specs` stay alive until `Show` returns, which is the last use of the
    // pointers inside `COMDLG_FILTERSPEC`.
    unsafe {
        let (dialog, open): (IFileDialog, Option<IFileOpenDialog>) = if kind == Kind::Save {
            let save: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            (save.cast()?, None)
        } else {
            let open: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            (open.cast()?, Some(open))
        };

        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
        match kind {
            Kind::Folder => options |= FOS_PICKFOLDERS,
            Kind::Open if req.multiple => options |= FOS_ALLOWMULTISELECT,
            _ => {}
        }
        dialog.SetOptions(options)?;

        if let Some(title) = &req.title {
            let title = wide(title);
            // A failed title only leaves the dialog's default one.
            let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
        }

        let filters = if kind == Kind::Folder {
            Vec::new()
        } else {
            req.windows_filters()
        };
        let names: Vec<Vec<u16>> = filters.iter().map(|(n, _)| wide(n)).collect();
        let specs: Vec<Vec<u16>> = filters.iter().map(|(_, s)| wide(s)).collect();
        if !filters.is_empty() {
            let types: Vec<COMDLG_FILTERSPEC> = names
                .iter()
                .zip(&specs)
                .map(|(n, s)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(n.as_ptr()),
                    pszSpec: PCWSTR(s.as_ptr()),
                })
                .collect();
            dialog.SetFileTypes(&types)?;
            dialog.SetFileTypeIndex(1)?;
        }
        if kind == Kind::Save {
            if let Some(ext) = req.default_extension() {
                let ext = wide(ext);
                let _ = dialog.SetDefaultExtension(PCWSTR(ext.as_ptr()));
            }
            if let Some(name) = &req.file_name {
                let name = wide(name);
                let _ = dialog.SetFileName(PCWSTR(name.as_ptr()));
            }
        }
        if let Some(dir) = &req.directory {
            let dir = wide(dir);
            // A folder that does not exist leaves the system's choice.
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(
                PCWSTR(dir.as_ptr()),
                None::<&IBindCtx>,
            ) {
                let _ = dialog.SetFolder(&item);
            }
        }

        dialog.Show(None)?;

        let mut paths = Vec::new();
        if let Some(open) = open {
            let items = open.GetResults()?;
            for i in 0..items.GetCount()? {
                paths.push(item_path(&items.GetItemAt(i)?)?);
            }
        } else {
            paths.push(item_path(&dialog.GetResult()?)?);
        }
        Ok(paths)
    }
}

/// The file system path of a shell item.
///
/// # Safety
/// `item` must be a live `IShellItem`.
unsafe fn item_path(item: &IShellItem) -> windows::core::Result<PathBuf> {
    let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
    // SAFETY: `name` is a NUL-terminated string this side owns; it is copied,
    // then freed with `CoTaskMemFree`.
    let path = PathBuf::from(OsString::from_wide(name.as_wide()));
    CoTaskMemFree(Some(name.0 as *const c_void));
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::FileDialog;

    #[test]
    fn wide_strings_end_in_nul() {
        assert_eq!(wide("ab"), [97, 98, 0]);
    }

    /// Needs a desktop session and someone to click.
    #[test]
    #[ignore = "opens a real dialog"]
    fn shows_the_shell_dialog() {
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(FileDialog::new()
            .filter("Text", &["txt"])
            .open(move |paths| tx.send(paths).unwrap()));
        let _ = rx.recv().unwrap();
    }
}
