//! The OpenURI portal, with `xdg-open` as the fallback, and the file
//! manager's `ShowItems` D-Bus call.

use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};

use ashpd::desktop::open_uri::{OpenDirectoryRequest, OpenFileRequest};
use ashpd::{zbus, Uri};

pub(super) const SUPPORTED: bool = true;

pub(super) fn open_uri(uri: &str) {
    let sent = Uri::parse(uri)
        .ok()
        .map(|parsed| async_io::block_on(OpenFileRequest::default().send_uri(&parsed)).is_ok());
    if sent != Some(true) {
        xdg_open(uri);
    }
}

pub(super) fn open_path(path: &Path) {
    // OpenFile launches the default handler for folders too (inode/directory).
    // OpenDirectory would show the folder's parent with it selected instead.
    let sent = File::open(path)
        .ok()
        .map(|file| async_io::block_on(OpenFileRequest::default().send_file(&file)).is_ok());
    if sent != Some(true) {
        xdg_open(&path.to_string_lossy());
    }
}

pub(super) fn reveal_path(path: &Path) {
    let uri = super::file_uri(&path.to_string_lossy());
    if async_io::block_on(show_items(&uri)).is_ok() {
        return;
    }
    // Inside a sandbox FileManager1 is blocked; the portal's OpenDirectory
    // shows the folder holding the path with the path selected.
    let portal = File::open(path)
        .ok()
        .map(|file| async_io::block_on(OpenDirectoryRequest::default().send(&file)).is_ok());
    if portal != Some(true) {
        // Nothing can select it: open the folder holding it.
        match path.parent() {
            Some(parent) if !path.is_dir() => open_path(parent),
            _ => open_path(path),
        }
    }
}

async fn show_items(uri: &str) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    connection
        .call_method(
            Some("org.freedesktop.FileManager1"),
            "/org/freedesktop/FileManager1",
            Some("org.freedesktop.FileManager1"),
            "ShowItems",
            &(vec![uri], ""),
        )
        .await?;
    Ok(())
}

/// Runs `xdg-open` and waits for it, so the child is reaped. The argument is
/// a validated URI (it starts with a letter) or an absolute path (it starts
/// with `/`), so it cannot be read as an option.
fn xdg_open(target: &str) {
    let _ = Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
