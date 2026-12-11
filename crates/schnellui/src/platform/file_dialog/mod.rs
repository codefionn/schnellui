//! Native file open and save dialogs.
//!
//! [`FileDialog`] is a builder. [`FileDialog::open`] and [`FileDialog::save`]
//! show the platform's own dialog on a worker thread and hand the result to a
//! completion closure, as [`pick_folder`](super::pick_folder) does.
//!
//! * Linux asks the XDG desktop portal (`FileChooser`).
//! * Windows shows the shell's `IFileOpenDialog` and `IFileSaveDialog` on a
//!   worker thread.
//! * macOS shows an `NSOpenPanel` or `NSSavePanel`. AppKit only allows that
//!   on the main thread, so the call returns `false` from any other thread.
//!   The UI thread of a windowed app is the main thread.
//! * Other targets have no native dialog and return `false`.

use std::fmt;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
#[path = "unsupported.rs"]
mod imp;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod imp;

/// The completion closure a backend calls once, on its own thread (or on the
/// main thread for macOS). It gets no paths when the user cancels or the
/// dialog fails.
pub(crate) type Done = Box<dyn FnOnce(Vec<PathBuf>) + Send + 'static>;

/// What a dialog asks the user for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Open,
    Save,
    Folder,
}

/// Why [`FileFilter::new`] refused a filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterError {
    /// No usable extension was given.
    NoExtensions,
    /// An extension holds a character a file pattern would read as syntax,
    /// such as `*`, `?`, `/`, `;`, a bracket or a space.
    InvalidExtension(String),
}

impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoExtensions => f.write_str("a file filter needs at least one extension"),
            Self::InvalidExtension(ext) => write!(f, "{ext:?} is not a file extension"),
        }
    }
}

impl std::error::Error for FilterError {}

/// A named set of file extensions, such as "Images" with `png` and `jpg`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    name: String,
    /// Extensions without a dot. A lone `*` means every file.
    extensions: Vec<String>,
}

impl FileFilter {
    /// Builds a filter. Each extension may carry a leading `.` or `*.`
    /// (`".png"`, `"*.png"`, `"png"`). `"*"` accepts every file. A blank name
    /// falls back to the extension list.
    pub fn new(name: &str, extensions: &[&str]) -> Result<Self, FilterError> {
        let mut clean: Vec<String> = Vec::with_capacity(extensions.len());
        for ext in extensions {
            let ext = normalize_extension(ext)?;
            if !clean.iter().any(|e| e.eq_ignore_ascii_case(&ext)) {
                clean.push(ext);
            }
        }
        if clean.is_empty() {
            return Err(FilterError::NoExtensions);
        }
        if clean.iter().any(|e| e == "*") {
            clean = vec!["*".to_owned()];
        }
        let name = name.trim();
        let name = if name.is_empty() {
            clean.join(", ")
        } else {
            name.to_owned()
        };
        Ok(Self {
            name,
            extensions: clean,
        })
    }

    /// The label the dialog shows.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The extensions without a dot; `["*"]` for every file.
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    fn matches_all(&self) -> bool {
        self.extensions.first().is_some_and(|e| e == "*")
    }

    /// The portal's glob patterns. The portal matches globs case-sensitively,
    /// so `png` becomes `*.[pP][nN][gG]`.
    #[allow(dead_code)] // only the Linux backend and the tests call it
    fn portal_globs(&self) -> Vec<String> {
        if self.matches_all() {
            return vec!["*".to_owned()];
        }
        self.extensions
            .iter()
            .map(|ext| {
                let mut glob = String::with_capacity(2 + ext.len() * 4);
                glob.push_str("*.");
                for c in ext.chars() {
                    if c.is_ascii_alphabetic() {
                        glob.push('[');
                        glob.push(c.to_ascii_lowercase());
                        glob.push(c.to_ascii_uppercase());
                        glob.push(']');
                    } else {
                        glob.push(c);
                    }
                }
                glob
            })
            .collect()
    }

    /// The Windows `COMDLG_FILTERSPEC` pattern: `*.png;*.jpg`. Windows
    /// matches case-insensitively.
    #[allow(dead_code)] // only the Windows backend and the tests call it
    fn windows_spec(&self) -> String {
        if self.matches_all() {
            return "*.*".to_owned();
        }
        let mut spec = String::new();
        for (i, ext) in self.extensions.iter().enumerate() {
            if i > 0 {
                spec.push(';');
            }
            spec.push_str("*.");
            spec.push_str(ext);
        }
        spec
    }

    /// The Windows label, which shows the pattern the way the system's own
    /// dialogs do: `Images (*.png;*.jpg)`.
    #[allow(dead_code)] // only the Windows backend and the tests call it
    fn windows_label(&self) -> String {
        format!("{} ({})", self.name, self.windows_spec())
    }
}

/// Strips a leading `*.` or `.` and rejects pattern syntax.
fn normalize_extension(ext: &str) -> Result<String, FilterError> {
    let trimmed = ext.trim();
    let bare = trimmed
        .strip_prefix("*.")
        .or_else(|| trimmed.strip_prefix('.'))
        .unwrap_or(trimmed);
    if bare == "*" {
        return Ok("*".to_owned());
    }
    let bad = |c: char| {
        c.is_whitespace()
            || c.is_control()
            || matches!(
                c,
                '*' | '?' | '/' | '\\' | ';' | ',' | '[' | ']' | '"' | '<' | '>' | '|'
            )
    };
    if bare.is_empty() || bare.chars().any(bad) {
        return Err(if trimmed.is_empty() {
            FilterError::NoExtensions
        } else {
            FilterError::InvalidExtension(ext.to_owned())
        });
    }
    Ok(bare.to_owned())
}

/// Everything a backend needs, already validated.
#[derive(Clone, Debug, Default)]
pub(crate) struct Request {
    pub(crate) kind: Option<Kind>,
    pub(crate) title: Option<String>,
    pub(crate) filters: Vec<FileFilter>,
    pub(crate) directory: Option<PathBuf>,
    pub(crate) file_name: Option<String>,
    pub(crate) multiple: bool,
}

impl Request {
    #[allow(dead_code)] // unused where no backend exists
    pub(crate) fn kind(&self) -> Kind {
        self.kind.unwrap_or(Kind::Open)
    }

    /// The filters in the portal's form: a label and glob patterns.
    #[allow(dead_code)] // only the Linux backend and the tests call it
    pub(crate) fn portal_filters(&self) -> Vec<(String, Vec<String>)> {
        self.filters
            .iter()
            .map(|f| (f.name.clone(), f.portal_globs()))
            .collect()
    }

    /// The filters in the Windows form: label and `;`-separated pattern.
    #[allow(dead_code)] // only the Windows backend and the tests call it
    pub(crate) fn windows_filters(&self) -> Vec<(String, String)> {
        self.filters
            .iter()
            .map(|f| (f.windows_label(), f.windows_spec()))
            .collect()
    }

    /// The extension a Windows save dialog adds when the user types none: the
    /// first one of the first filter, unless that filter takes every file.
    #[allow(dead_code)] // only the Windows backend and the tests call it
    pub(crate) fn default_extension(&self) -> Option<&str> {
        let first = self.filters.first()?;
        if first.matches_all() {
            return None;
        }
        first.extensions.first().map(String::as_str)
    }

    /// The extensions macOS panels allow: every filter's, lower-cased and
    /// without duplicates. `None` means no restriction, because there is no
    /// filter or one of them takes every file. (A panel has a single allowed
    /// list, not one per filter.)
    #[allow(dead_code)] // only the macOS backend and the tests call it
    pub(crate) fn allowed_extensions(&self) -> Option<Vec<String>> {
        if self.filters.is_empty() || self.filters.iter().any(FileFilter::matches_all) {
            return None;
        }
        let mut all: Vec<String> = Vec::new();
        for ext in self.filters.iter().flat_map(|f| &f.extensions) {
            let ext = ext.to_ascii_lowercase();
            if !all.contains(&ext) {
                all.push(ext);
            }
        }
        Some(all)
    }
}

/// Shows a dialog; false when this target or thread cannot.
pub(crate) fn show(request: Request, done: Done) -> bool {
    imp::show(request, done)
}

/// A native open or save dialog.
///
/// ```no_run
/// use schnellui::platform::FileDialog;
///
/// let started = FileDialog::new()
///     .title("Open a document")
///     .filter("Text", &["txt", "md"])
///     .filter("All files", &["*"])
///     .multiple(true)
///     .open(|paths| println!("chose {} files", paths.len()));
/// if !started {
///     // No native dialog here: offer another way to enter a path.
/// }
/// ```
///
/// The dialog runs off the UI thread (on macOS, on it, see the module docs).
/// The completion closure runs on whichever thread shows the dialog, so it
/// typically sets a signal and calls
/// [`RedrawSignal::request_redraw`](crate::RedrawSignal::request_redraw).
#[derive(Clone, Debug, Default)]
pub struct FileDialog {
    request: Request,
}

impl FileDialog {
    /// A dialog with no title, filters or start folder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether this target has native file dialogs at all. On macOS they
    /// still need the main thread.
    pub fn supported() -> bool {
        cfg!(any(
            target_os = "linux",
            target_os = "windows",
            target_os = "macos"
        ))
    }

    /// The window title.
    pub fn title(mut self, title: &str) -> Self {
        self.request.title = Some(title.to_owned());
        self
    }

    /// Adds a filter, shown in the order added. The first one is selected at
    /// the start. Extensions are written `"png"`, `".png"` or `"*.png"`, and
    /// `"*"` takes every file. A filter [`FileFilter::new`] would refuse is
    /// left out; use [`FileDialog::add_filter`] to see the error.
    pub fn filter(self, name: &str, extensions: &[&str]) -> Self {
        match FileFilter::new(name, extensions) {
            Ok(filter) => self.add_filter(filter),
            Err(_) => self,
        }
    }

    /// Adds a filter that was built, and checked, ahead of time.
    pub fn add_filter(mut self, filter: FileFilter) -> Self {
        self.request.filters.push(filter);
        self
    }

    /// The folder the dialog starts in.
    pub fn directory(mut self, path: impl AsRef<Path>) -> Self {
        self.request.directory = Some(path.as_ref().to_path_buf());
        self
    }

    /// The suggested file name of a save dialog. Open dialogs ignore it.
    pub fn file_name(mut self, name: &str) -> Self {
        self.request.file_name = Some(name.to_owned());
        self
    }

    /// Whether an open dialog accepts several files. Save dialogs ignore it.
    pub fn multiple(mut self, multiple: bool) -> Self {
        self.request.multiple = multiple;
        self
    }

    /// Asks the user for files to open. `done` gets the chosen paths, or none
    /// when the user cancels or the dialog fails. Returns whether a dialog was
    /// started; when it is `false`, `done` is never called.
    pub fn open(self, done: impl FnOnce(Vec<PathBuf>) + Send + 'static) -> bool {
        let mut request = self.request;
        request.kind = Some(Kind::Open);
        show(request, Box::new(done))
    }

    /// Asks the user where to save. `done` gets the chosen path, or `None` on
    /// cancel or failure. Returns whether a dialog was started; when it is
    /// `false`, `done` is never called.
    pub fn save(self, done: impl FnOnce(Option<PathBuf>) + Send + 'static) -> bool {
        let mut request = self.request;
        request.kind = Some(Kind::Save);
        request.multiple = false;
        show(
            request,
            Box::new(move |paths| done(paths.into_iter().next())),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(name: &str, exts: &[&str]) -> FileFilter {
        FileFilter::new(name, exts).unwrap()
    }

    #[test]
    fn extensions_are_normalized() {
        let f = filter("Images", &[".png", "*.JPG", "gif", "PNG"]);
        assert_eq!(f.extensions(), ["png", "JPG", "gif"]);
        assert_eq!(f.name(), "Images");
    }

    #[test]
    fn a_blank_name_lists_the_extensions() {
        assert_eq!(filter("  ", &["txt", "md"]).name(), "txt, md");
    }

    #[test]
    fn invalid_filters_are_refused() {
        assert_eq!(FileFilter::new("x", &[]), Err(FilterError::NoExtensions));
        assert_eq!(FileFilter::new("x", &[""]), Err(FilterError::NoExtensions));
        assert_eq!(
            FileFilter::new("x", &["."]),
            Err(FilterError::InvalidExtension(".".into()))
        );
        for bad in ["a/b", "a;b", "a b", "t*xt", "a[b]", "*.*.txt", "a?"] {
            assert_eq!(
                FileFilter::new("x", &["ok", bad]),
                Err(FilterError::InvalidExtension(bad.into())),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_wildcard_takes_every_file() {
        let f = filter("All", &["png", "*"]);
        assert_eq!(f.extensions(), ["*"]);
        assert_eq!(f.portal_globs(), ["*"]);
        assert_eq!(f.windows_spec(), "*.*");
        assert_eq!(filter("All", &["*.*"]).extensions().len(), 1);
    }

    #[test]
    fn the_builder_keeps_valid_filters_in_order() {
        let d = FileDialog::new()
            .title("Open")
            .filter("Text", &["txt"])
            .filter("Broken", &["a/b"])
            .filter("Docs", &["md", "rst"])
            .directory("/srv/docs")
            .file_name("notes.txt")
            .multiple(true);
        let r = &d.request;
        assert_eq!(r.title.as_deref(), Some("Open"));
        assert_eq!(r.filters.len(), 2);
        assert_eq!(r.filters[1].name(), "Docs");
        assert_eq!(r.directory.as_deref(), Some(Path::new("/srv/docs")));
        assert_eq!(r.file_name.as_deref(), Some("notes.txt"));
        assert!(r.multiple);
    }

    #[test]
    fn portal_filters_match_case_insensitively() {
        let r = FileDialog::new()
            .filter("Images", &["png", "tar.gz", "7z"])
            .request;
        assert_eq!(
            r.portal_filters(),
            [(
                "Images".to_owned(),
                vec![
                    "*.[pP][nN][gG]".to_owned(),
                    "*.[tT][aA][rR].[gG][zZ]".to_owned(),
                    "*.7[zZ]".to_owned()
                ]
            )]
        );
    }

    #[test]
    fn windows_filters_join_patterns() {
        let r = FileDialog::new()
            .filter("Images", &["png", "jpg"])
            .filter("All files", &["*"])
            .request;
        assert_eq!(
            r.windows_filters(),
            [
                ("Images (*.png;*.jpg)".to_owned(), "*.png;*.jpg".to_owned()),
                ("All files (*.*)".to_owned(), "*.*".to_owned()),
            ]
        );
        assert_eq!(r.default_extension(), Some("png"));
    }

    #[test]
    fn no_default_extension_for_a_catch_all_first_filter() {
        let r = FileDialog::new()
            .filter("All", &["*"])
            .filter("Text", &["txt"])
            .request;
        assert_eq!(r.default_extension(), None);
        assert_eq!(Request::default().default_extension(), None);
    }

    #[test]
    fn macos_allows_the_union_of_extensions() {
        let r = FileDialog::new()
            .filter("Images", &["PNG", "jpg"])
            .filter("More", &["png", "gif"])
            .request;
        assert_eq!(r.allowed_extensions().unwrap(), ["png", "jpg", "gif"]);
        let any = FileDialog::new()
            .filter("Text", &["txt"])
            .filter("All", &["*"])
            .request;
        assert_eq!(any.allowed_extensions(), None);
        assert_eq!(Request::default().allowed_extensions(), None);
    }

    #[test]
    fn errors_read_plainly() {
        assert_eq!(
            FilterError::InvalidExtension("a/b".into()).to_string(),
            "\"a/b\" is not a file extension"
        );
    }
}
