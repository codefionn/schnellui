//! `NSOpenPanel` and `NSSavePanel`.
//!
//! AppKit panels belong to the main thread, so `show` returns `false` from
//! any other thread, as the tray does. The panel is not modal: the completion
//! handler runs on the main thread when the user closes it.
//!
//! Filters become one list of allowed extensions (`allowedFileTypes`). That
//! property is deprecated since macOS 12 in favor of `allowedContentTypes`,
//! but it takes plain extensions and works without the UniformTypeIdentifiers
//! bindings.

use std::cell::Cell;
use std::path::PathBuf;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel, NSSavePanel};
use objc2_foundation::{NSArray, NSString, NSURL};

use super::{Done, Kind, Request};

pub(super) fn show(request: Request, done: Done) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let kind = request.kind();
    let done = Cell::new(Some(done));
    if kind == Kind::Save {
        let panel = NSSavePanel::savePanel(mtm);
        configure(&panel, &request);
        if let Some(name) = &request.file_name {
            panel.setNameFieldStringValue(&NSString::from_str(name));
        }
        let held = panel.clone();
        let handler = RcBlock::new(move |response: NSModalResponse| {
            let mut paths = Vec::new();
            if response == NSModalResponseOK {
                if let Some(path) = held.URL().and_then(|url| url_path(&url)) {
                    paths.push(path);
                }
            }
            if let Some(done) = done.take() {
                done(paths);
            }
        });
        panel.beginWithCompletionHandler(&handler);
    } else {
        let panel = NSOpenPanel::openPanel(mtm);
        configure(&panel, &request);
        let folder = kind == Kind::Folder;
        panel.setCanChooseFiles(!folder);
        panel.setCanChooseDirectories(folder);
        panel.setCanCreateDirectories(folder);
        panel.setAllowsMultipleSelection(request.multiple && !folder);
        let held = panel.clone();
        let handler = RcBlock::new(move |response: NSModalResponse| {
            let mut paths = Vec::new();
            if response == NSModalResponseOK {
                paths.extend(held.URLs().iter().filter_map(|url| url_path(&url)));
            }
            if let Some(done) = done.take() {
                done(paths);
            }
        });
        panel.beginWithCompletionHandler(&handler);
    }
    true
}

/// The settings both panels share.
fn configure(panel: &NSSavePanel, request: &Request) {
    if let Some(title) = &request.title {
        panel.setMessage(Some(&NSString::from_str(title)));
    }
    if let Some(dir) = &request.directory {
        if let Some(dir) = dir.to_str() {
            let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(dir), true);
            panel.setDirectoryURL(Some(&url));
        }
    }
    if request.kind() != Kind::Folder {
        if let Some(exts) = request.allowed_extensions() {
            let exts: Vec<Retained<NSString>> =
                exts.iter().map(|e| NSString::from_str(e)).collect();
            #[allow(deprecated)]
            panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&exts)));
        }
    }
}

fn url_path(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|p| PathBuf::from(p.to_string()))
}
