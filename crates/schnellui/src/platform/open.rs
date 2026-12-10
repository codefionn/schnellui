//! Open links, files and folders with the system's default app.
//!
//! [`open_uri`] hands a link to the default handler for its scheme (the
//! browser for `https`, the mail client for `mailto`). [`open_path`] opens a file or
//! folder with its default app, and [`reveal_path`] shows it selected in the
//! file manager.
//!
//! The calls do not block. They check their argument on the calling thread and
//! return the verdict as a [`Result`]. The system call then runs on a worker
//! thread, and its outcome is not reported: the user sees the app that opened,
//! or nothing. Call them from event handlers, never per frame.
//!
//! # Why only some schemes
//!
//! Links in a document, a chat message or a web page come from someone else.
//! Handing them straight to the system lets a link start whatever program has
//! registered its scheme, or open a local file with its default app. So
//! [`open_uri`] only accepts `http`, `https`, `mailto`, `file` and the schemes
//! the app registered for itself. Use [`open_uri_unchecked`] when the
//! link comes from the app's own code or the user chose it deliberately.
//!
//! * Linux: the OpenURI portal, or `xdg-open` when there is no portal. Revealing
//!   uses `org.freedesktop.FileManager1.ShowItems`, or opens the parent folder
//!   when no file manager answers.
//! * Windows: `ShellExecuteW` and `SHOpenFolderAndSelectItems`.
//! * macOS: `NSWorkspace`.
//! * Others: every call returns [`OpenError::Unsupported`].

use std::fmt;
use std::path::Path;

#[cfg(target_os = "linux")]
#[path = "open/linux.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "open/macos.rs"]
mod imp;
#[cfg(windows)]
#[path = "open/windows.rs"]
mod imp;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
#[path = "open/unsupported.rs"]
mod imp;

/// Why a request to open something was refused before it was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// The link or path was empty.
    Empty,
    /// The text has no `scheme:` prefix, so it is not a URI.
    NotAUri,
    /// The text has a control character in it.
    InvalidCharacter,
    /// The scheme is not on the allow-list. Use [`open_uri_unchecked`] if the
    /// link is trusted.
    SchemeNotAllowed(String),
    /// The path is relative. Only absolute paths are opened.
    RelativePath,
    /// This target has no way to open things, or the worker thread could not
    /// start.
    Unsupported,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::Empty => f.write_str("nothing to open"),
            OpenError::NotAUri => f.write_str("not a URI: it has no scheme"),
            OpenError::InvalidCharacter => f.write_str("control characters cannot be opened"),
            OpenError::SchemeNotAllowed(scheme) => {
                write!(f, "the {scheme:?} scheme is not allowed here")
            }
            OpenError::RelativePath => f.write_str("only absolute paths can be opened"),
            OpenError::Unsupported => f.write_str("opening is not supported on this platform"),
        }
    }
}

impl std::error::Error for OpenError {}

/// Schemes [`open_uri`] always accepts.
const BUILTIN_SCHEMES: &[&str] = &["http", "https", "mailto", "file"];

/// Whether the app registered `scheme` as its own. This is the hook for
/// registering URL schemes: until an app can do that, the answer is no.
fn registered_scheme(_scheme: &str) -> bool {
    false
}

fn scheme_allowed(scheme: &str) -> bool {
    BUILTIN_SCHEMES
        .iter()
        .any(|s| s.eq_ignore_ascii_case(scheme))
        || registered_scheme(scheme)
}

/// The scheme of `uri`: a letter, then letters, digits, `+`, `-` or `.`, then
/// a colon. At least two characters, so a Windows drive such as `C:` is not
/// taken for one.
fn scheme_of(uri: &str) -> Option<&str> {
    let scheme = &uri[..uri.find(':')?];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    let ok = first.is_ascii_alphabetic()
        && scheme.len() >= 2
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    ok.then_some(scheme)
}

fn validate_uri(uri: &str, checked: bool) -> Result<(), OpenError> {
    if uri.is_empty() {
        return Err(OpenError::Empty);
    }
    if uri.chars().any(char::is_control) {
        return Err(OpenError::InvalidCharacter);
    }
    let scheme = scheme_of(uri).ok_or(OpenError::NotAUri)?;
    if checked && !scheme_allowed(scheme) {
        return Err(OpenError::SchemeNotAllowed(scheme.to_ascii_lowercase()));
    }
    Ok(())
}

fn validate_path(path: &Path) -> Result<(), OpenError> {
    if path.as_os_str().is_empty() {
        return Err(OpenError::Empty);
    }
    if path.to_string_lossy().contains('\0') {
        return Err(OpenError::InvalidCharacter);
    }
    if !path.is_absolute() {
        return Err(OpenError::RelativePath);
    }
    Ok(())
}

fn spawn(job: impl FnOnce() + Send + 'static) -> Result<(), OpenError> {
    std::thread::Builder::new()
        .name("schnellui-open".into())
        .spawn(job)
        .map(drop)
        .map_err(|_| OpenError::Unsupported)
}

/// Opens a link with the default app for its scheme.
///
/// Only `http`, `https`, `mailto`, `file` and schemes the app registered are
/// accepted, because links often come from untrusted text. See the
/// [module docs](self). Returns once the request is queued on a worker thread.
///
/// ```no_run
/// use schnellui::platform::{open_uri, OpenError};
///
/// assert!(open_uri("https://example.com/docs").is_ok());
/// assert_eq!(
///     open_uri("vscode://settings"),
///     Err(OpenError::SchemeNotAllowed("vscode".into()))
/// );
/// ```
pub fn open_uri(uri: &str) -> Result<(), OpenError> {
    validate_uri(uri, true)?;
    start_uri(uri)
}

/// Like [`open_uri`] but accepts any scheme. Only pass links the app made
/// itself or the user chose on purpose, never text taken from a document.
pub fn open_uri_unchecked(uri: &str) -> Result<(), OpenError> {
    validate_uri(uri, false)?;
    start_uri(uri)
}

fn start_uri(uri: &str) -> Result<(), OpenError> {
    if !imp::SUPPORTED {
        return Err(OpenError::Unsupported);
    }
    let uri = uri.to_owned();
    spawn(move || imp::open_uri(&uri))
}

/// Opens an absolute file or folder path with its default app.
pub fn open_path(path: impl AsRef<Path>) -> Result<(), OpenError> {
    let path = path.as_ref();
    validate_path(path)?;
    if !imp::SUPPORTED {
        return Err(OpenError::Unsupported);
    }
    let path = path.to_path_buf();
    spawn(move || imp::open_path(&path))
}

/// Shows an absolute path selected in the system file manager.
///
/// Where the file manager cannot select an item, its parent folder opens
/// instead.
pub fn reveal_path(path: impl AsRef<Path>) -> Result<(), OpenError> {
    let path = path.as_ref();
    validate_path(path)?;
    if !imp::SUPPORTED {
        return Err(OpenError::Unsupported);
    }
    let path = path.to_path_buf();
    spawn(move || imp::reveal_path(&path))
}

/// A `file://` URI for an absolute Unix path, percent-encoding everything
/// outside the unreserved set and `/`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn file_uri(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 7);
    out.push_str("file://");
    for &b in path.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_refused() {
        assert_eq!(open_uri(""), Err(OpenError::Empty));
        assert_eq!(open_uri_unchecked(""), Err(OpenError::Empty));
        assert_eq!(open_path(""), Err(OpenError::Empty));
        assert_eq!(reveal_path(""), Err(OpenError::Empty));
    }

    #[test]
    fn text_without_a_scheme_is_refused() {
        for text in [
            "example.com",
            "/usr/bin",
            ":nothing",
            "1http://x",
            "C:\\temp",
            "a b:c",
        ] {
            assert_eq!(open_uri(text), Err(OpenError::NotAUri), "{text}");
        }
    }

    #[test]
    fn control_characters_are_refused() {
        assert_eq!(
            open_uri("https://x.dev/\n--flag"),
            Err(OpenError::InvalidCharacter)
        );
        assert_eq!(open_path("/tmp/a\0b"), Err(OpenError::InvalidCharacter));
    }

    #[test]
    fn schemes_are_checked_against_the_allow_list() {
        assert_eq!(
            open_uri("javascript:alert(1)"),
            Err(OpenError::SchemeNotAllowed("javascript".into()))
        );
        assert_eq!(
            validate_uri("SteaM://run/1", true),
            Err(OpenError::SchemeNotAllowed("steam".into()))
        );
        for ok in [
            "https://example.com",
            "HTTP://example.com",
            "mailto:a@b.c",
            "file:///tmp/x",
        ] {
            assert_eq!(validate_uri(ok, true), Ok(()), "{ok}");
        }
    }

    #[test]
    fn unchecked_accepts_any_scheme_but_still_needs_one() {
        assert_eq!(validate_uri("vscode://settings", false), Ok(()));
        assert_eq!(open_uri_unchecked("settings"), Err(OpenError::NotAUri));
    }

    #[test]
    fn relative_paths_are_refused() {
        assert_eq!(open_path("notes.txt"), Err(OpenError::RelativePath));
        assert_eq!(reveal_path("../notes.txt"), Err(OpenError::RelativePath));
    }

    #[test]
    fn absolute_paths_validate() {
        #[cfg(unix)]
        assert_eq!(validate_path(Path::new("/tmp/x")), Ok(()));
        #[cfg(windows)]
        assert_eq!(validate_path(Path::new("C:\\temp\\x")), Ok(()));
    }

    #[test]
    fn file_uris_are_percent_encoded() {
        assert_eq!(
            file_uri("/home/me/my docs/é.txt"),
            "file:///home/me/my%20docs/%C3%A9.txt"
        );
    }

    #[test]
    fn errors_display() {
        assert!(OpenError::SchemeNotAllowed("x".into())
            .to_string()
            .contains("scheme"));
    }
}
