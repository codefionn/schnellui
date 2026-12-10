//! The single instance channel on Windows: a named pipe per user and session.
//!
//! The pipe's name holds the instance name, the session id and the user's
//! name, so each user in each session has a channel of their own. The primary
//! creates the pipe's first instance with `FILE_FLAG_FIRST_PIPE_INSTANCE`, which
//! fails with `ERROR_ACCESS_DENIED` while any instance of that name exists:
//! the later start is then a secondary. The pipe refuses remote clients, and
//! its default security lets only the creating user, administrators and the
//! system write to it.
//!
//! The listener keeps that one instance open for as long as it runs and
//! reconnects it after each client, so the name always has an instance and
//! no second start can become a primary in between. A client that comes while
//! the server handles another sees `ERROR_PIPE_BUSY` and waits with
//! `WaitNamedPipeW`. A secondary that arrives before [`Server::listen`]
//! connects to the waiting instance and its message waits in the pipe.
//!
//! Byte mode pipes cannot shut down one direction, so a message goes as its
//! length (a little-endian u32) and then its bytes. The server answers with
//! [`ACK`] and waits for the client to close its end before disconnecting,
//! since a disconnect throws away an answer not yet read. Every read and
//! write is overlapped and gives up after a few seconds, so one stuck client
//! cannot hold up the next. Dropping the listener sets an event that ends
//! any wait at once.
//!
//! This file is type-checked from other hosts but has not run on Windows.

use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
    INFINITE,
};
use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use super::{decode, InstanceError, ACK, MAX_MESSAGE};

/// How long one side waits for the other's bytes.
const PATIENCE: Duration = Duration::from_secs(3);
/// The pipe's buffer size each way, a hint to the system.
const BUFFER: u32 = 4096;
/// Room for a user name: `UNLEN` and the terminating 0.
const USER_UNITS: usize = 257;
/// The most characters of the user's name that go into the pipe's name,
/// which may be 256 long.
const USER_CHARS: usize = 64;

/// An owned kernel handle, closed on drop.
struct Handle(HANDLE);

// SAFETY: a kernel handle is a process-wide value that any thread may use.
unsafe impl Send for Handle {}
// SAFETY: as above; the calls made through a shared one (`SetEvent`,
// waits) are thread safe.
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is owned and closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// A manual-reset event, not set.
fn event() -> io::Result<Handle> {
    // SAFETY: no pointers but the null ones, which mean defaults.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(Handle(event))
}

pub(super) enum Claim {
    Primary(Server),
    Secondary(Client),
}

pub(super) struct Server {
    /// The first instance. Holding it holds the name.
    pipe: Handle,
}

pub(super) struct Client {
    /// The pipe's name, 0-terminated UTF-16.
    name: Vec<u16>,
}

pub(super) fn claim(name: &str) -> Result<Claim, InstanceError> {
    let name = pipe_name(name)?;
    match create_pipe(&name) {
        Ok(pipe) => Ok(Claim::Primary(Server { pipe })),
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
            Ok(Claim::Secondary(Client { name }))
        }
        Err(e) => Err(e.into()),
    }
}

/// `\\.\pipe\schnellui.<name>.<session id>.<user name>`, 0-terminated.
fn pipe_name(name: &str) -> Result<Vec<u16>, InstanceError> {
    let mut session = 0u32;
    // SAFETY: `session` is a valid out pointer.
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let mut user = [0u16; USER_UNITS];
    let mut units = USER_UNITS as u32;
    // SAFETY: `user` is writable for `units` UTF-16 units.
    if unsafe { GetUserNameW(user.as_mut_ptr(), &mut units) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // `units` counts the terminating 0.
    let user = String::from_utf16_lossy(&user[..(units as usize).saturating_sub(1)]);
    let path = format!(
        r"\\.\pipe\schnellui.{name}.{session}.{}",
        sanitize_user(&user)
    );
    Ok(path.encode_utf16().chain([0]).collect())
}

/// The user's name as ASCII letters, digits, `.`, `_` and `-`; any other
/// character becomes `_`. Cut to [`USER_CHARS`].
fn sanitize_user(user: &str) -> String {
    let user: String = user
        .chars()
        .take(USER_CHARS)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if user.is_empty() {
        "_".to_owned()
    } else {
        user
    }
}

/// Creates the pipe's first instance; it fails with `ERROR_ACCESS_DENIED`
/// when the name has one already.
fn create_pipe(name: &[u16]) -> io::Result<Handle> {
    // SAFETY: `name` is a 0-terminated UTF-16 string; a null security
    // attributes pointer means the default security.
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            std::ptr::null(),
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(Handle(pipe))
}

impl Server {
    pub(super) fn listen(self, mut on_message: Box<dyn FnMut(Vec<String>) + Send>) -> Listener {
        // Without the stop event the thread could not be ended, so it does not
        // start, and the name goes with the dropped pipe.
        let Ok(stop) = event().map(Arc::new) else {
            return Listener {
                stop: None,
                thread: None,
            };
        };
        let thread = std::thread::Builder::new()
            .name("schnellui-instance".into())
            .spawn({
                let stop = stop.clone();
                let pipe = self.pipe;
                move || serve(&pipe, &stop, &mut on_message)
            })
            .ok();
        Listener {
            stop: Some(stop),
            thread,
        }
    }
}

/// Whether the stop event is set.
fn stopped(stop: &Handle) -> bool {
    // SAFETY: the event is live; a zero timeout only tests it.
    unsafe { WaitForSingleObject(stop.0, 0) == WAIT_OBJECT_0 }
}

/// Takes one client after the other on `pipe` until `stop` is set.
fn serve(pipe: &Handle, stop: &Handle, on_message: &mut dyn FnMut(Vec<String>)) {
    let Ok(done) = event() else {
        return;
    };
    let io = Io {
        pipe: pipe.0,
        done: done.0,
        stop: stop.0,
    };
    while !stopped(stop) {
        let connected = io
            .run(None, |overlapped| {
                // SAFETY: the pipe is live and `overlapped` stays put until
                // the call is done or cancelled.
                unsafe { ConnectNamedPipe(pipe.0, overlapped) }
            })
            .map(drop)
            .or_else(|e| match e.raw_os_error() {
                // The client connected between two calls.
                Some(code) if code == ERROR_PIPE_CONNECTED as i32 => Ok(()),
                _ => Err(e),
            });
        let message = match connected {
            Ok(()) => receive(&io),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => break,
            Err(_) => {
                // Such as a client that came and went before the call
                // (`ERROR_NO_DATA`). A short pause keeps a lasting failure
                // from spinning.
                std::thread::sleep(Duration::from_millis(50));
                None
            }
        };
        // SAFETY: the pipe is live; disconnecting an idle instance is harmless.
        unsafe { DisconnectNamedPipe(pipe.0) };
        if let Some(message) = message {
            on_message(message);
        }
    }
}

/// Reads one message and answers it. `None` for a message that did not
/// arrive whole in time or does not decode; the sender then sees no answer.
fn receive(io: &Io) -> Option<Vec<String>> {
    let deadline = Some(Instant::now() + PATIENCE);
    let mut length = [0u8; 4];
    io.read_exact(deadline, &mut length).ok()?;
    let length = usize::try_from(u32::from_le_bytes(length)).ok()?;
    if length > MAX_MESSAGE {
        return None;
    }
    let mut bytes = vec![0u8; length];
    io.read_exact(deadline, &mut bytes).ok()?;
    let message = decode(&bytes)?;
    io.write_all(deadline, &[ACK]).ok()?;
    // Wait for the client to close its end: it has read the answer then.
    // The read ends with `ERROR_BROKEN_PIPE`, or at the deadline.
    let mut rest = [0u8; 1];
    let _ = io.read_exact(deadline, &mut rest);
    Some(message)
}

pub(super) struct Listener {
    /// Set on drop to end the thread's waits. `None` when no thread runs.
    stop: Option<Arc<Handle>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(stop) = &self.stop {
            // SAFETY: the event is live until the last `Arc` goes.
            unsafe { SetEvent(stop.0) };
        }
        // The thread closes the pipe when it ends, which gives up the name.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Client {
    pub(super) fn send(&self, bytes: &[u8]) -> Result<(), InstanceError> {
        let pipe = self.open()?;
        let mut server = 0u32;
        // SAFETY: the pipe is live and `server` is a valid out pointer.
        if unsafe { GetNamedPipeServerProcessId(pipe.0, &mut server) } != 0 {
            // Lets the primary bring its window to the front, which Windows
            // allows only the foreground process and those it names.
            // SAFETY: no memory preconditions.
            unsafe { AllowSetForegroundWindow(server) };
        }
        let done = event()?;
        let io = Io {
            pipe: pipe.0,
            done: done.0,
            stop: std::ptr::null_mut(),
        };
        let length = u32::try_from(bytes.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the message is too long"))?;
        let deadline = Some(Instant::now() + PATIENCE);
        io.write_all(deadline, &length.to_le_bytes())?;
        io.write_all(deadline, bytes)?;
        let mut answer = [0u8; 1];
        match io.read_exact(deadline, &mut answer) {
            Ok(()) if answer[0] == ACK => Ok(()),
            _ => Err(InstanceError::NoAnswer),
        }
    }

    /// Connects to the primary's pipe. Waits while its instance is busy with
    /// another client, and retries for a moment while it is missing: the
    /// primary may be on its way out, or a new one on its way in.
    fn open(&self) -> Result<Handle, InstanceError> {
        let busy_until = Instant::now() + PATIENCE;
        let mut tries = 0;
        loop {
            // SAFETY: the name is a 0-terminated UTF-16 string. The security
            // flags let the server only identify us, never act as us.
            let pipe = unsafe {
                CreateFileW(
                    self.name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    std::ptr::null_mut(),
                )
            };
            if pipe != INVALID_HANDLE_VALUE {
                return Ok(Handle(pipe));
            }
            let error = io::Error::last_os_error();
            match error.raw_os_error().map(|code| code as u32) {
                Some(ERROR_PIPE_BUSY) => {
                    let left = busy_until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(InstanceError::NoAnswer);
                    }
                    let millis = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
                    // SAFETY: as above. A timeout just leads to the next try.
                    unsafe { WaitNamedPipeW(self.name.as_ptr(), millis) };
                }
                Some(ERROR_FILE_NOT_FOUND) if tries < 20 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                _ => return Err(error.into()),
            }
        }
    }
}

/// One side of a connected pipe opened for overlapped I/O, with the event
/// its calls signal and the stop event (null on the client side).
struct Io {
    pipe: HANDLE,
    done: HANDLE,
    stop: HANDLE,
}

impl Io {
    /// Starts an overlapped call and waits until it is done, `deadline`
    /// passes or the stop event is set. On the last two the call is
    /// cancelled and the error is `TimedOut` or `Interrupted`. Returns the
    /// bytes moved.
    fn run(
        &self,
        deadline: Option<Instant>,
        call: impl FnOnce(*mut OVERLAPPED) -> BOOL,
    ) -> io::Result<u32> {
        let mut overlapped = OVERLAPPED {
            hEvent: self.done,
            ..Default::default()
        };
        if call(&mut overlapped) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        // Done at once or pending, the event is set when the call ends.
        let timeout = deadline.map_or(INFINITE, |deadline| {
            let left = deadline.saturating_duration_since(Instant::now());
            u32::try_from(left.as_millis()).map_or(INFINITE - 1, |ms| ms.min(INFINITE - 1))
        });
        let handles = [self.done, self.stop];
        let count = if self.stop.is_null() { 1 } else { 2 };
        let mut moved = 0u32;
        // SAFETY: the handles are live events. `overlapped` stays in place
        // until the call has ended: either it signalled, or it is cancelled
        // and `GetOverlappedResult` waits for the cancellation to land.
        unsafe {
            let woke = WaitForMultipleObjects(count, handles.as_ptr(), 0, timeout);
            if woke == WAIT_OBJECT_0 {
                if GetOverlappedResult(self.pipe, &overlapped, &mut moved, 0) == 0 {
                    return Err(io::Error::last_os_error());
                }
                return Ok(moved);
            }
            CancelIoEx(self.pipe, &overlapped);
            GetOverlappedResult(self.pipe, &overlapped, &mut moved, 1);
        }
        Err(if count == 2 && woke_stop(&handles) {
            io::ErrorKind::Interrupted.into()
        } else {
            io::ErrorKind::TimedOut.into()
        })
    }

    fn read_exact(&self, deadline: Option<Instant>, buffer: &mut [u8]) -> io::Result<()> {
        let mut filled = 0;
        while filled < buffer.len() {
            let rest = &mut buffer[filled..];
            let want = u32::try_from(rest.len()).unwrap_or(u32::MAX);
            let read = self.run(deadline, |overlapped| {
                // SAFETY: `rest` is writable for `want` bytes and outlives
                // the call, which `run` waits for.
                unsafe {
                    ReadFile(
                        self.pipe,
                        rest.as_mut_ptr(),
                        want,
                        std::ptr::null_mut(),
                        overlapped,
                    )
                }
            })?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            filled += read as usize;
        }
        Ok(())
    }

    fn write_all(&self, deadline: Option<Instant>, bytes: &[u8]) -> io::Result<()> {
        let mut sent = 0;
        while sent < bytes.len() {
            let rest = &bytes[sent..];
            let want = u32::try_from(rest.len()).unwrap_or(u32::MAX);
            let wrote = self.run(deadline, |overlapped| {
                // SAFETY: `rest` is readable for `want` bytes and outlives
                // the call, which `run` waits for.
                unsafe {
                    WriteFile(
                        self.pipe,
                        rest.as_ptr(),
                        want,
                        std::ptr::null_mut(),
                        overlapped,
                    )
                }
            })?;
            if wrote == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            sent += wrote as usize;
        }
        Ok(())
    }
}

/// Whether the stop event, the second of `handles`, is set.
fn woke_stop(handles: &[HANDLE; 2]) -> bool {
    // SAFETY: the event is live; a zero timeout only tests it.
    unsafe { WaitForSingleObject(handles[1], 0) == WAIT_OBJECT_0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_names_become_plain_ascii() {
        assert_eq!(sanitize_user("fionn"), "fionn");
        assert_eq!(sanitize_user("José Müller"), "Jos__M_ller");
        assert_eq!(sanitize_user(r"DOMAIN\user"), "DOMAIN_user");
        assert_eq!(sanitize_user(""), "_");
        assert_eq!(sanitize_user(&"x".repeat(100)).len(), USER_CHARS);
    }
}
