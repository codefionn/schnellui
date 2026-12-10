//! `NSWorkspace`. Its open calls are safe off the main thread.

use std::path::Path;

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSString, NSURL};

pub(super) const SUPPORTED: bool = true;

pub(super) fn open_uri(uri: &str) {
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(uri)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

pub(super) fn open_path(path: &Path) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSWorkspace::sharedWorkspace().openURL(&url);
}

pub(super) fn reveal_path(path: &Path) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_slice(&[&*url]));
}
