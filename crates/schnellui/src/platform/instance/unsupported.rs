//! No single instance channel on this target.

use super::InstanceError;

pub(super) enum Claim {
    Primary(Server),
    Secondary(Client),
}

pub(super) struct Server;
pub(super) struct Client;
pub(super) struct Listener;

pub(super) fn claim(_: &str) -> Result<Claim, InstanceError> {
    Err(InstanceError::Unsupported)
}

impl Server {
    pub(super) fn listen(self, _: Box<dyn FnMut(Vec<String>) + Send>) -> Listener {
        Listener
    }
}

impl Client {
    pub(super) fn send(&self, _: &[u8]) -> Result<(), InstanceError> {
        Err(InstanceError::Unsupported)
    }
}
