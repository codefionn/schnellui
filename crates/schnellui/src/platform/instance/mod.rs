//! One running copy of an app per user and name: a second start hands its
//! arguments to the first and ends.
//!
//! [`claim_instance`] either makes this process the primary one, which gets
//! an [`InstanceServer`], or finds a primary already running and returns an
//! [`InstanceClient`] to it. The server receives every later start's message
//! (a list of strings, usually its arguments) on a thread of its own.
//! Jump list tasks on Windows and desktop actions on Linux start the program
//! again with an action; this is how the action reaches the running app.
//! [`App::serve_instance`](crate::App::serve_instance) runs the handler on
//! the UI thread.
//!
//! - **Linux and other Unix** use a lock file and a Unix socket in
//!   `$XDG_RUNTIME_DIR`, which only the user can open. **macOS** uses the
//!   per-user `$TMPDIR`.
//! - **Windows** uses a named pipe whose name holds the user's name and the
//!   session, refuses remote clients, and lets the receiving process bring
//!   its window to the front.
//!
//! The lock goes when the server drops or the process ends, also by a crash,
//! so a stale lock never keeps the next start out.

use std::fmt;

#[cfg(unix)]
#[path = "unix.rs"]
mod imp;
#[cfg(not(any(unix, windows)))]
#[path = "unsupported.rs"]
mod imp;
#[cfg(windows)]
#[path = "windows.rs"]
mod imp;

/// The longest message, in bytes on the wire.
pub(crate) const MAX_MESSAGE: usize = 64 * 1024;
/// The first bytes of every message.
const MAGIC: &[u8; 4] = b"SUI1";
/// What the server answers once it took a message.
pub(crate) const ACK: u8 = 1;

/// Who runs first.
#[derive(Debug)]
pub enum InstanceClaim {
    /// No other process holds the name: this one is the primary.
    Primary(InstanceServer),
    /// Another process is the primary; send it a message and end.
    Secondary(InstanceClient),
}

/// Why the single instance channel did not work.
#[derive(Debug)]
pub enum InstanceError {
    /// The name is empty, too long, or has characters other than ASCII
    /// letters, digits, `.`, `_` and `-`.
    InvalidName,
    /// This target has no channel, or no private place for one (no
    /// `$XDG_RUNTIME_DIR`). Run as the primary without one.
    Unsupported,
    /// The primary did not take the message in time.
    NoAnswer,
    Io(std::io::Error),
}

impl fmt::Display for InstanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName => f.write_str("the instance name is not valid"),
            Self::Unsupported => f.write_str("no single instance channel on this system"),
            Self::NoAnswer => f.write_str("the running instance did not answer"),
            Self::Io(e) => write!(f, "the single instance channel failed: {e}"),
        }
    }
}

impl std::error::Error for InstanceError {}

impl From<std::io::Error> for InstanceError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Makes this process the primary for `name`, or finds the primary.
///
/// `name` is ASCII letters, digits, `.`, `_` and `-`, at most 64 long, such
/// as the app id. Use another name for each data folder an app may run
/// with, so two copies on two folders do not meet.
///
/// # Errors
///
/// [`InstanceError::InvalidName`], [`InstanceError::Unsupported`] where
/// there is no channel, or the system's error. A caller usually runs as the
/// primary then.
pub fn claim_instance(name: &str) -> Result<InstanceClaim, InstanceError> {
    if !valid_name(name) {
        return Err(InstanceError::InvalidName);
    }
    Ok(match imp::claim(name)? {
        imp::Claim::Primary(server) => InstanceClaim::Primary(InstanceServer { server }),
        imp::Claim::Secondary(client) => InstanceClaim::Secondary(InstanceClient { client }),
    })
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The primary's end. Holding it holds the name; dropping it lets the next
/// start become the primary.
pub struct InstanceServer {
    server: imp::Server,
}

impl InstanceServer {
    /// Starts taking messages on a thread of its own. Messages sent before
    /// this call wait until it runs. Dropping the returned listener stops
    /// listening and gives up the name.
    pub fn listen(self, on_message: impl FnMut(Vec<String>) + Send + 'static) -> InstanceListener {
        InstanceListener {
            _listener: self.server.listen(Box::new(on_message)),
        }
    }
}

impl fmt::Debug for InstanceServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstanceServer").finish_non_exhaustive()
    }
}

/// A server taking messages. Dropping it stops that and gives up the name.
pub struct InstanceListener {
    _listener: imp::Listener,
}

impl fmt::Debug for InstanceListener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstanceListener").finish_non_exhaustive()
    }
}

/// A later start's end, to send its message to the primary.
pub struct InstanceClient {
    client: imp::Client,
}

impl InstanceClient {
    /// Hands `message` to the primary and waits until it took it, a few
    /// seconds at most. On Windows it also lets the primary bring its window
    /// to the front.
    ///
    /// # Errors
    ///
    /// When the message is longer than 64 KiB, the primary ended meanwhile,
    /// or it did not answer.
    pub fn send(&self, message: &[String]) -> Result<(), InstanceError> {
        let bytes = encode(message).ok_or_else(|| {
            InstanceError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the message is too long",
            ))
        })?;
        self.client.send(&bytes)
    }
}

impl fmt::Debug for InstanceClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstanceClient").finish_non_exhaustive()
    }
}

/// The wire form: `SUI1`, the count as a little-endian u32, then each part as
/// a little-endian u32 length and UTF-8 bytes. `None` above [`MAX_MESSAGE`].
pub(crate) fn encode(message: &[String]) -> Option<Vec<u8>> {
    let mut out = Vec::from(&MAGIC[..]);
    out.extend_from_slice(&u32::try_from(message.len()).ok()?.to_le_bytes());
    for part in message {
        out.extend_from_slice(&u32::try_from(part.len()).ok()?.to_le_bytes());
        out.extend_from_slice(part.as_bytes());
        if out.len() > MAX_MESSAGE {
            return None;
        }
    }
    Some(out)
}

/// Reads one message back. `None` for anything malformed.
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
pub(crate) fn decode(bytes: &[u8]) -> Option<Vec<String>> {
    fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        if bytes.len() < n {
            return None;
        }
        let (head, rest) = bytes.split_at(n);
        *bytes = rest;
        Some(head)
    }
    fn number(bytes: &mut &[u8]) -> Option<usize> {
        let raw: [u8; 4] = take(bytes, 4)?.try_into().ok()?;
        usize::try_from(u32::from_le_bytes(raw)).ok()
    }
    if bytes.len() > MAX_MESSAGE {
        return None;
    }
    let mut rest = bytes;
    if take(&mut rest, 4)? != MAGIC {
        return None;
    }
    let count = number(&mut rest)?;
    // Each part takes at least its length: a count past that is a lie.
    if count > rest.len() / 4 {
        return None;
    }
    let mut parts = Vec::with_capacity(count);
    for _ in 0..count {
        let len = number(&mut rest)?;
        parts.push(String::from_utf8(take(&mut rest, len)?.to_vec()).ok()?);
    }
    rest.is_empty().then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_ascii() {
        assert!(valid_name("eu.codefionn.gacast-0f3a"));
        assert!(!valid_name(""));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("ä"));
        assert!(!valid_name(&"a".repeat(65)));
        assert!(matches!(
            claim_instance("../x"),
            Err(InstanceError::InvalidName)
        ));
    }

    #[test]
    fn messages_go_there_and_back() {
        let message = vec![
            "--action".to_owned(),
            "join:!room:host".to_owned(),
            String::new(),
        ];
        let bytes = encode(&message).unwrap();
        assert_eq!(decode(&bytes), Some(message));
        assert_eq!(decode(&encode(&[]).unwrap()), Some(Vec::new()));
    }

    #[test]
    fn malformed_messages_are_refused() {
        let bytes = encode(&["ab".to_owned()]).unwrap();
        assert!(decode(&bytes[..bytes.len() - 1]).is_none(), "cut short");
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(decode(&longer).is_none(), "trailing bytes");
        assert!(decode(b"XXXX\0\0\0\0").is_none(), "wrong magic");
        let mut lying = Vec::from(&MAGIC[..]);
        lying.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&lying).is_none(), "a count past the bytes");
        let mut bad_utf8 = Vec::from(&MAGIC[..]);
        bad_utf8.extend_from_slice(&1u32.to_le_bytes());
        bad_utf8.extend_from_slice(&1u32.to_le_bytes());
        bad_utf8.push(0xff);
        assert!(decode(&bad_utf8).is_none());
        assert!(encode(&["x".repeat(MAX_MESSAGE)]).is_none(), "too long");
    }

    #[cfg(unix)]
    #[test]
    fn a_second_claim_reaches_the_first() {
        // A private runtime dir, so the test never meets a running app.
        struct Dir(std::path::PathBuf);
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        impl Dir {
            fn path(&self) -> &std::path::Path {
                &self.0
            }
        }
        let dir = Dir(std::env::temp_dir().join(
            format!(
                "schnellui-instance-{}-{:?}",
                std::process::id(),
                std::time::SystemTime::now()
            )
            .replace([' ', '{', '}', ':', ','], ""),
        ));
        std::fs::create_dir_all(dir.path()).unwrap();
        let name = "schnellui-test-instance";
        let Ok(imp::Claim::Primary(server)) = imp::claim_in(dir.path(), name) else {
            panic!("the first claim is the primary");
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let server = InstanceServer { server };
        // A message sent before the server listens waits for it.
        let Ok(imp::Claim::Secondary(early)) = imp::claim_in(dir.path(), name) else {
            panic!("a second claim finds the primary");
        };
        let early = std::thread::spawn(move || {
            InstanceClient { client: early }.send(&["early".to_owned()])
        });
        let listener = server.listen(move |message| tx.send(message).unwrap());
        early.join().unwrap().unwrap();
        let timeout = std::time::Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(timeout).unwrap(), vec!["early".to_owned()]);
        let Ok(imp::Claim::Secondary(client)) = imp::claim_in(dir.path(), name) else {
            panic!("still the primary's");
        };
        InstanceClient { client }
            .send(&["--action".to_owned(), "mute".to_owned()])
            .unwrap();
        assert_eq!(
            rx.recv_timeout(timeout).unwrap(),
            vec!["--action".to_owned(), "mute".to_owned()]
        );
        // Garbage on the socket is dropped and the server keeps going.
        {
            use std::io::Write as _;
            let mut raw =
                std::os::unix::net::UnixStream::connect(dir.path().join(format!("{name}.sock")))
                    .unwrap();
            raw.write_all(b"nonsense").unwrap();
        }
        drop(listener);
        assert!(
            matches!(imp::claim_in(dir.path(), name), Ok(imp::Claim::Primary(_))),
            "a dropped listener gives the name up"
        );
        assert!(rx.try_recv().is_err());
    }
}
