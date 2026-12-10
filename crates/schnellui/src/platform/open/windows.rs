//! `ShellExecuteW` and `SHOpenFolderAndSelectItems`.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::{w, PCWSTR};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    ILFree, SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub(super) const SUPPORTED: bool = true;

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

fn shell_open(target: &[u16]) {
    // SAFETY: `target` is NUL-terminated and outlives the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub(super) fn open_uri(uri: &str) {
    shell_open(&wide(uri));
}

pub(super) fn open_path(path: &Path) {
    shell_open(&wide(path));
}

pub(super) fn reveal_path(path: &Path) {
    let name = wide(path);
    // SAFETY: COM is initialized for this thread before use and released after
    // the item list is freed.
    let selected = unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let mut item = std::ptr::null_mut();
        let parsed = SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut item, 0, None).is_ok();
        let selected =
            parsed && !item.is_null() && SHOpenFolderAndSelectItems(item, None, 0).is_ok();
        if !item.is_null() {
            ILFree(Some(item));
        }
        if initialized {
            CoUninitialize();
        }
        selected
    };
    if !selected {
        if let Some(parent) = path.parent() {
            open_path(parent);
        }
    }
}
