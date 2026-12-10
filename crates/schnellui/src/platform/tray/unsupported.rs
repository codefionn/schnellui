//! No tray on this target: showing reports `Unsupported` at once.

use std::sync::Arc;

use super::{Sink, TrayError, TrayIcon};

pub(super) const SUPPORTED: bool = false;

pub(super) struct Session;

impl Session {
    pub(super) fn update(&mut self, _icon: &TrayIcon) {}
}

pub(super) fn start(_icon: &TrayIcon, sink: Arc<Sink>) -> Session {
    sink.failed(TrayError::Unsupported);
    Session
}
