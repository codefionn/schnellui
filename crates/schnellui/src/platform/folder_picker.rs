//! The platform's native folder chooser.

use std::path::PathBuf;

use super::file_dialog::{self, Kind, Request};

/// Asks the user to choose a folder with the platform's own dialog.
///
/// The dialog runs on its own thread, so the call returns at once. `done`
/// receives the chosen folder, or `None` when the user cancels or the dialog
/// fails. The return value indicates whether this target has a native chooser;
/// when it is `false`, `done` is never called.
///
/// Linux asks the XDG desktop portal, Windows shows the shell's folder dialog
/// (`IFileOpenDialog`) and macOS shows an `NSOpenPanel`. AppKit only allows
/// that on the main thread, so on macOS the call returns `false` from any
/// other thread. Other targets have no chooser. See
/// [`FileDialog`](super::FileDialog) for files.
pub fn pick_folder(title: &str, done: impl FnOnce(Option<PathBuf>) + Send + 'static) -> bool {
    let request = Request {
        kind: Some(Kind::Folder),
        title: Some(title.to_owned()),
        ..Request::default()
    };
    file_dialog::show(
        request,
        Box::new(move |paths| done(paths.into_iter().next())),
    )
}
