//! No way to open anything on this target.

use std::path::Path;

pub(super) const SUPPORTED: bool = false;

pub(super) fn open_uri(_uri: &str) {}

pub(super) fn open_path(_path: &Path) {}

pub(super) fn reveal_path(_path: &Path) {}
