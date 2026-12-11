//! The XDG desktop portal's `FileChooser`.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use ashpd::desktop::file_chooser::{FileFilter as PortalFilter, SelectedFiles};

use super::{Done, Kind, Request};

pub(super) fn show(request: Request, done: Done) -> bool {
    std::thread::Builder::new()
        .name("schnellui-file-dialog".into())
        .spawn(move || {
            let paths = async_io::block_on(run(&request)).unwrap_or_default();
            done(paths);
        })
        .is_ok()
}

async fn run(req: &Request) -> Option<Vec<PathBuf>> {
    let kind = req.kind();
    let filters: Vec<PortalFilter> = if kind == Kind::Folder {
        Vec::new()
    } else {
        req.portal_filters()
            .iter()
            .map(|(name, globs)| globs.iter().fold(PortalFilter::new(name), |f, g| f.glob(g)))
            .collect()
    };
    // The portal rejects a path with an interior NUL, so such a start folder
    // is dropped instead of failing the whole dialog.
    let folder: Option<&Path> = req
        .directory
        .as_deref()
        .filter(|d| !d.as_os_str().as_bytes().contains(&0));
    let title = req.title.as_deref();
    let files = match kind {
        Kind::Save => SelectedFiles::save_file()
            .title(title)
            .modal(true)
            .current_name(req.file_name.as_deref())
            .filters(filters)
            .current_folder::<&Path>(folder)
            .ok()?
            .send()
            .await
            .ok()?
            .response()
            .ok()?,
        Kind::Open | Kind::Folder => SelectedFiles::open_file()
            .title(title)
            .modal(true)
            .multiple(req.multiple && kind == Kind::Open)
            .directory(kind == Kind::Folder)
            .filters(filters)
            .current_folder::<&Path>(folder)
            .ok()?
            .send()
            .await
            .ok()?
            .response()
            .ok()?,
    };
    Some(
        files
            .uris()
            .iter()
            .filter_map(|uri| file_path(uri.as_str()))
            .collect(),
    )
}

/// Decodes a `file://` URI into a local path.
fn file_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = &rest[rest.find('/')?..];
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::FileDialog;

    #[test]
    fn decodes_file_uris() {
        assert_eq!(
            file_path("file:///home/me/my%20repo").as_deref(),
            Some(Path::new("/home/me/my repo"))
        );
        assert_eq!(
            file_path("file://localhost/srv/app").as_deref(),
            Some(Path::new("/srv/app"))
        );
        assert_eq!(file_path("https://example.com/x"), None);
        assert_eq!(file_path("file:///bad%2"), None);
    }

    /// Needs a desktop session with a portal and someone to click.
    #[test]
    #[ignore = "opens a real portal dialog"]
    fn shows_the_portal_dialog() {
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(FileDialog::new()
            .title("schnellui test: pick or cancel")
            .filter("Text", &["txt"])
            .open(move |paths| tx.send(paths).unwrap()));
        let _ = rx.recv().unwrap();
    }
}
