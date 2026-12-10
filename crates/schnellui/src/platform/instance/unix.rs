//! The single instance channel on Unix: a lock file and a socket in a folder
//! only the user can open.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::{decode, InstanceError, ACK, MAX_MESSAGE};

/// How long one side waits for the other's bytes.
const PATIENCE: Duration = Duration::from_secs(3);

pub(super) enum Claim {
    Primary(Server),
    Secondary(Client),
}

pub(super) struct Server {
    /// Held for as long as this process is the primary.
    lock: File,
    socket: PathBuf,
    listener: UnixListener,
}

pub(super) struct Client {
    socket: PathBuf,
}

/// The folder for the lock and the socket: `$XDG_RUNTIME_DIR`, and on macOS
/// the per-user `$TMPDIR` without it.
fn private_dir() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir());
    if cfg!(target_os = "macos") {
        return runtime.or_else(|| Some(std::env::temp_dir()));
    }
    runtime
}

pub(super) fn claim(name: &str) -> Result<Claim, InstanceError> {
    claim_in(&private_dir().ok_or(InstanceError::Unsupported)?, name)
}

pub(super) fn claim_in(dir: &Path, name: &str) -> Result<Claim, InstanceError> {
    let socket = dir.join(format!("{name}.sock"));
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join(format!("{name}.lock")))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Claim::Secondary(Client { socket })),
        Err(TryLockError::Error(e)) => return Err(e.into()),
    }
    // A socket left by a crashed primary is in the way; the lock says nobody
    // listens on it.
    match std::fs::remove_file(&socket) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let listener = UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(Claim::Primary(Server {
        lock,
        socket,
        listener,
    }))
}

impl Server {
    pub(super) fn listen(self, mut on_message: Box<dyn FnMut(Vec<String>) + Send>) -> Listener {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("schnellui-instance".into())
            .spawn({
                let stop = stop.clone();
                let listener = self.listener;
                move || {
                    for stream in listener.incoming() {
                        if stop.load(Ordering::SeqCst) {
                            break;
                        }
                        let Ok(mut stream) = stream else {
                            continue;
                        };
                        if let Some(message) = receive(&mut stream) {
                            on_message(message);
                        }
                    }
                }
            })
            .ok();
        Listener {
            stop,
            thread,
            socket: self.socket,
            _lock: self.lock,
        }
    }
}

/// Reads one message and answers it. `None` for a message that did not
/// arrive whole or does not decode; the sender then sees no answer.
fn receive(stream: &mut UnixStream) -> Option<Vec<String>> {
    stream.set_read_timeout(Some(PATIENCE)).ok()?;
    stream.set_write_timeout(Some(PATIENCE)).ok()?;
    let mut bytes = Vec::new();
    // One byte past the limit tells an oversized message from a full one.
    let limit = u64::try_from(MAX_MESSAGE + 1).ok()?;
    Read::by_ref(stream)
        .take(limit)
        .read_to_end(&mut bytes)
        .ok()?;
    let message = decode(&bytes)?;
    stream.write_all(&[ACK]).ok()?;
    Some(message)
}

pub(super) struct Listener {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    socket: PathBuf,
    /// Dropped last: the name stays taken until the socket is gone.
    _lock: File,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept with a connection of our own.
        let _ = UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

impl Client {
    pub(super) fn send(&self, bytes: &[u8]) -> Result<(), InstanceError> {
        // The primary may hold the lock a moment before its socket is up.
        let mut tries = 0;
        let mut stream = loop {
            match UnixStream::connect(&self.socket) {
                Ok(stream) => break stream,
                Err(_) if tries < 20 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e.into()),
            }
        };
        stream.set_write_timeout(Some(PATIENCE))?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.write_all(bytes)?;
        stream.shutdown(std::net::Shutdown::Write)?;
        let mut answer = [0u8; 1];
        match stream.read_exact(&mut answer) {
            Ok(()) if answer[0] == ACK => Ok(()),
            _ => Err(InstanceError::NoAnswer),
        }
    }
}
