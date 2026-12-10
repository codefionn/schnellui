//! No jump list or dock menu on this target.

use std::sync::Arc;

use super::{JumpList, JumpListError, Sink};

pub(super) const SUPPORTED: bool = false;

pub(super) struct Session;

impl Session {
    pub(super) fn update(&mut self, _: &JumpList) {}
}

pub(super) fn start(_: &JumpList, sink: Arc<Sink>) -> Session {
    sink.failed(JumpListError::Unsupported);
    Session
}
