//! Targets without a native file dialog (Android, wasm32).

use super::{Done, Request};

pub(super) fn show(_request: Request, _done: Done) -> bool {
    false
}
