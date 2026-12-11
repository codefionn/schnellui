//! Opening links, files and folders with the programs the user chose for them.
//!
//! [`open_url`] hands a link to the handler of its scheme, usually the
//! browser. [`open_path`] opens a file with its default program and a folder
//! in the file manager. [`reveal_path`] shows a file or folder selected in the
//! file manager window of its parent folder.
//!
//! Windows asks the shell (`ShellExecuteExW`, `SHOpenFolderAndSelectItems`),
//! macOS asks `NSWorkspace`, and Linux asks the XDG desktop portal's OpenURI
//! interface, which works the same in and out of Flatpak, and falls back to
//! the file manager's `org.freedesktop.FileManager1` interface and
//! `xdg-open` where no portal answers. Other targets report
//! [`OpenError::Unsupported`].
//!
//! Every call blocks until the system took the request, which can take a
//! moment (a portal asking which program to use, the shell starting a
//! handler), so call them off the UI thread.
//!
//! The caller decides what may be opened. A link hands its scheme's handler
//! whatever it names, and opening a program's file runs it on Windows, as a
//! double click in the file manager would.

use std::fmt;
use std::path::{Path, PathBuf};

/// Why the system did not open a link or path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// This target has no way to open things.
    Unsupported,
    /// The link has no scheme, or holds whitespace or control characters,
    /// or the path cannot be named to the system.
    Invalid,
    /// The user dismissed the system's choice of program.
    Cancelled,
    /// The system refused or failed, with its reason.
    Failed(String),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("this system cannot open links or files"),
            Self::Invalid => f.write_str("not a link or path the system can open"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for OpenError {}

/// Opens `url` with the handler of its scheme, such as the browser for
/// `https`. Blocks until the system took it; see the module docs.
pub fn open_url(url: &str) -> Result<(), OpenError> {
    if !is_url(url) {
        return Err(OpenError::Invalid);
    }
    imp::open_url(url)
}

/// Opens the file at `path` with its default program, or the folder at
/// `path` in the file manager. A relative path is taken from the current
/// directory. Blocks until the system took it; see the module docs.
pub fn open_path(path: &Path) -> Result<(), OpenError> {
    imp::open_path(&absolute(path)?)
}

/// Shows the file or folder at `path` selected in the file manager, in a
/// window on its parent folder. A relative path is taken from the current
/// directory. Blocks until the system took it; see the module docs.
pub fn reveal_path(path: &Path) -> Result<(), OpenError> {
    imp::reveal_path(&absolute(path)?)
}

fn absolute(path: &Path) -> Result<PathBuf, OpenError> {
    if path.as_os_str().is_empty() {
        return Err(OpenError::Invalid);
    }
    std::path::absolute(path).map_err(|_| OpenError::Invalid)
}

/// Whether `url` starts with a scheme (RFC 3986: a letter, then letters,
/// digits, `+`, `-` or `.`, then `:`) and holds no whitespace or control
/// characters. A one-letter scheme is refused, as it is a Windows drive
/// letter, which the shell would take for a path to a program.
fn is_url(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    scheme.len() >= 2
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// `file://` URI of an absolute path given as its bytes: every byte other
/// than unreserved characters and `/` percent-encoded, as the file manager
/// interface and portal fallbacks expect.
#[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
fn file_uri(path: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut uri = String::with_capacity(7 + path.len());
    uri.push_str("file://");
    for &byte in path {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            uri.push(byte as char);
        } else {
            uri.push('%');
            uri.push(HEX[usize::from(byte >> 4)] as char);
            uri.push(HEX[usize::from(byte & 0xf)] as char);
        }
    }
    uri
}

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::Foundation::ERROR_CANCELLED;
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::UI::Shell::{
        ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteExW,
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use super::OpenError;

    pub(super) fn open_url(url: &str) -> Result<(), OpenError> {
        shell_execute(OsStr::new(url))
    }

    pub(super) fn open_path(path: &Path) -> Result<(), OpenError> {
        shell_execute(path.as_os_str())
    }

    pub(super) fn reveal_path(path: &Path) -> Result<(), OpenError> {
        let path = wide(path.as_os_str())?;
        with_com(|| {
            // SAFETY: `path` is NUL-terminated and outlives the call. The
            // returned ID list is freed below, and only after its last use.
            let list = unsafe { ILCreateFromPathW(path.as_ptr()) };
            if list.is_null() {
                return Err(OpenError::Failed(last_error()));
            }
            // SAFETY: `list` is a live absolute ID list. With no children
            // named, the shell opens its parent and selects it.
            let hr = unsafe { SHOpenFolderAndSelectItems(list, 0, ptr::null(), 0) };
            // SAFETY: `list` came from `ILCreateFromPathW` and is not used again.
            unsafe { ILFree(list) };
            if hr < 0 {
                return Err(OpenError::Failed(
                    std::io::Error::from_raw_os_error(hr).to_string(),
                ));
            }
            Ok(())
        })
    }

    /// Runs the default verb on `file`, a link or an absolute path.
    fn shell_execute(file: &OsStr) -> Result<(), OpenError> {
        let file = wide(file)?;
        with_com(|| {
            // SAFETY: every field the shell reads is set: the size, the mask,
            // a NUL-terminated `lpFile` that outlives the call, and zeros for
            // the rest, which mean no window, the default verb, no parameters
            // and the current directory.
            let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            // Wait for the handler to start, as this thread may end right
            // after, and report failures here rather than in a message box.
            info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
            info.lpFile = file.as_ptr();
            info.nShow = SW_SHOWNORMAL;
            // SAFETY: `info` is filled in as described above.
            if unsafe { ShellExecuteExW(&mut info) } != 0 {
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            // The user closed the shell's "how do you want to open this".
            if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
                return Err(OpenError::Cancelled);
            }
            Err(OpenError::Failed(error.to_string()))
        })
    }

    /// Runs `f` with COM set up on this thread, as the shell needs it for
    /// handlers and namespace extensions. A thread whose COM already runs
    /// in another mode keeps it.
    fn with_com<T>(f: impl FnOnce() -> T) -> T {
        // SAFETY: plain COM setup on the calling thread; it is undone below
        // only when it succeeded, as COM requires.
        let initialized = unsafe {
            CoInitializeEx(
                ptr::null::<c_void>(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        } >= 0;
        let result = f();
        if initialized {
            // SAFETY: pairs with the successful `CoInitializeEx` above.
            unsafe { CoUninitialize() };
        }
        result
    }

    /// `text` as UTF-16 with a closing NUL. A NUL inside it would cut it
    /// short, so it is refused.
    fn wide(text: &OsStr) -> Result<Vec<u16>, OpenError> {
        let mut wide: Vec<u16> = text.encode_wide().collect();
        if wide.contains(&0) {
            return Err(OpenError::Invalid);
        }
        wide.push(0);
        Ok(wide)
    }

    fn last_error() -> String {
        std::io::Error::last_os_error().to_string()
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::Path;

    use objc2::rc::Retained;
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSArray, NSString, NSURL};

    use super::OpenError;

    pub(super) fn open_url(url: &str) -> Result<(), OpenError> {
        let url = NSURL::URLWithString(&NSString::from_str(url)).ok_or(OpenError::Invalid)?;
        open(&url)
    }

    pub(super) fn open_path(path: &Path) -> Result<(), OpenError> {
        let url = file_url(path)?;
        open(&url)
    }

    pub(super) fn reveal_path(path: &Path) -> Result<(), OpenError> {
        let url = file_url(path)?;
        NSWorkspace::sharedWorkspace()
            .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
        Ok(())
    }

    fn open(url: &NSURL) -> Result<(), OpenError> {
        if NSWorkspace::sharedWorkspace().openURL(url) {
            Ok(())
        } else {
            Err(OpenError::Failed("no application opened it".to_owned()))
        }
    }

    fn file_url(path: &Path) -> Result<Retained<NSURL>, OpenError> {
        let path = path.to_str().ok_or(OpenError::Invalid)?;
        Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use ashpd::desktop::open_uri::{OpenDirectoryRequest, OpenFileRequest};
    use ashpd::desktop::ResponseError;
    use ashpd::Uri;

    use super::{file_uri, OpenError};

    /// What the AppImage runtime sets for the program it starts. A program
    /// `xdg-open` starts would take them for its own AppImage.
    const APPIMAGE_VARS: [&str; 4] = ["APPIMAGE", "APPDIR", "ARGV0", "OWD"];
    /// How long `xdg-open` may run before it counts as done: it waits for a
    /// browser it started in the terminal's place, or for some handlers.
    const XDG_OPEN_WAIT: Duration = Duration::from_secs(5);

    /// What the portal said.
    enum Portal {
        /// The portal answered; nothing else to try.
        Done(Result<(), OpenError>),
        /// No portal, or one that refused the request: try the fallbacks.
        Unavailable,
    }

    pub(super) fn open_url(url: &str) -> Result<(), OpenError> {
        let Ok(uri) = Uri::parse(url) else {
            return Err(OpenError::Invalid);
        };
        let answer = portal(async { OpenFileRequest::default().send_uri(&uri).await?.response() });
        match answer {
            Portal::Done(result) => result,
            Portal::Unavailable => xdg_open(OsStr::new(url)),
        }
    }

    pub(super) fn open_path(path: &Path) -> Result<(), OpenError> {
        // The portal takes a file descriptor, never a path, so it works for
        // sandboxed apps too.
        let answer = match File::open(path) {
            Ok(file) => portal(async {
                OpenFileRequest::default()
                    .send_file(&file)
                    .await?
                    .response()
            }),
            Err(error) => return Err(OpenError::Failed(error.to_string())),
        };
        match answer {
            Portal::Done(result) => result,
            Portal::Unavailable => xdg_open(path.as_os_str()),
        }
    }

    pub(super) fn reveal_path(path: &Path) -> Result<(), OpenError> {
        let answer = match File::open(path) {
            Ok(file) => portal(async {
                OpenDirectoryRequest::default()
                    .send(&file)
                    .await?
                    .response()
            }),
            Err(error) => return Err(OpenError::Failed(error.to_string())),
        };
        if let Portal::Done(result) = answer {
            return result;
        }
        if show_items(path).is_ok() {
            return Ok(());
        }
        // Without a file manager interface, the parent folder opens with
        // nothing selected.
        xdg_open(path.parent().unwrap_or(path).as_os_str())
    }

    /// Sends one portal request on a short-lived executor. A cancelled
    /// choice of program is the user's answer; any other failure means the
    /// portal could not help.
    fn portal(request: impl std::future::Future<Output = Result<(), ashpd::Error>>) -> Portal {
        match async_io::block_on(request) {
            Ok(()) => Portal::Done(Ok(())),
            Err(ashpd::Error::Response(ResponseError::Cancelled)) => {
                Portal::Done(Err(OpenError::Cancelled))
            }
            Err(_) => Portal::Unavailable,
        }
    }

    /// Asks the file manager over `org.freedesktop.FileManager1` to show
    /// `path` selected, as Nautilus, Dolphin, Nemo and others offer.
    fn show_items(path: &Path) -> Result<(), ashpd::zbus::Error> {
        let uri = file_uri(path.as_os_str().as_bytes());
        async_io::block_on(async {
            let connection = ashpd::zbus::Connection::session().await?;
            connection
                .call_method(
                    Some("org.freedesktop.FileManager1"),
                    "/org/freedesktop/FileManager1",
                    Some("org.freedesktop.FileManager1"),
                    "ShowItems",
                    &(vec![uri.as_str()], ""),
                )
                .await?;
            Ok(())
        })
    }

    /// Runs `xdg-open` on `target`. One still running after
    /// [`XDG_OPEN_WAIT`] counts as done and is waited for on a thread.
    fn xdg_open(target: &OsStr) -> Result<(), OpenError> {
        let mut command = Command::new("xdg-open");
        command
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for var in APPIMAGE_VARS {
            command.env_remove(var);
        }
        let mut child = command
            .spawn()
            .map_err(|error| OpenError::Failed(format!("xdg-open did not start: {error}")))?;
        let deadline = Instant::now() + XDG_OPEN_WAIT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => {
                    return Err(OpenError::Failed(format!("xdg-open failed ({status})")))
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(None) | Err(_) => {
                    let _ = std::thread::Builder::new()
                        .name("schnellui-xdg-open".into())
                        .spawn(move || child.wait());
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
mod imp {
    use std::path::Path;

    use super::OpenError;

    pub(super) fn open_url(_url: &str) -> Result<(), OpenError> {
        Err(OpenError::Unsupported)
    }

    pub(super) fn open_path(_path: &Path) -> Result<(), OpenError> {
        Err(OpenError::Unsupported)
    }

    pub(super) fn reveal_path(_path: &Path) -> Result<(), OpenError> {
        Err(OpenError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_need_a_scheme_and_no_whitespace() {
        assert!(is_url("https://example.com/a?b=c#d"));
        assert!(is_url("mailto:me@example.com"));
        assert!(is_url("vscode://file/x"));
        assert!(is_url("git+ssh://host/repo"));
        assert!(!is_url(""));
        assert!(!is_url("example.com"));
        assert!(!is_url("C:\\Windows\\notepad.exe"));
        assert!(!is_url("c:/x"));
        assert!(!is_url("1http://x"));
        assert!(!is_url(":x"));
        assert!(!is_url("https://example.com/a b"));
        assert!(!is_url("https://example.com/\n"));
        assert!(!is_url("https://example.com/\u{7f}"));
    }

    #[test]
    fn empty_paths_are_refused_before_the_system_sees_them() {
        assert_eq!(open_path(Path::new("")), Err(OpenError::Invalid));
        assert_eq!(reveal_path(Path::new("")), Err(OpenError::Invalid));
        assert_eq!(open_url("no scheme"), Err(OpenError::Invalid));
    }

    #[test]
    fn file_uris_escape_all_but_unreserved_bytes() {
        assert_eq!(file_uri(b"/home/me/my repo"), "file:///home/me/my%20repo");
        assert_eq!(file_uri(b"/a/b-c_d.e~f"), "file:///a/b-c_d.e~f");
        assert_eq!(file_uri(b"/x/%#?\xff"), "file:///x/%25%23%3F%FF");
    }
}
