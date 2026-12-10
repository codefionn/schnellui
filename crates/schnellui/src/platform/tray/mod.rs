//! An icon in the system tray (the notification area on Windows, the status
//! area on macOS, a StatusNotifierItem on Linux desktops) with a menu.
//!
//! An app describes the icon as a [`TrayIcon`]: a picture, a tooltip and a
//! menu of [`TrayItem`]s. [`Tray::show`] puts it up and returns at once;
//! clicks and chosen items arrive as [`TrayEvent`]s on a thread the backend
//! owns, so the callback is `Send`. [`Tray::update`] swaps in a new
//! picture, tooltip or menu. Dropping the [`Tray`] takes the icon down.
//! [`App::tray`](crate::App::tray) wraps this for the window host, which runs
//! the handlers on the UI thread.
//!
//! Each system does it differently:
//!
//! - **Linux** registers a StatusNotifierItem with the desktop's
//!   `org.kde.StatusNotifierWatcher` over D-Bus, with a `com.canonical.dbusmenu`
//!   menu. KDE Plasma, XFCE, Cinnamon, MATE, LXQt, Budgie and the tray bars of
//!   tiling setups such as waybar have a watcher. GNOME needs the AppIndicator
//!   extension, which Ubuntu and Fedora ship. Without a watcher the backend
//!   reports [`TrayError::NoHost`].
//! - **Windows** adds a notification area icon with `Shell_NotifyIconW` from a
//!   thread that owns a hidden window, and shows the menu with
//!   `TrackPopupMenu` on a right click. A restarted Explorer gets the icon
//!   again.
//! - **macOS** puts an `NSStatusItem` in the menu bar. It must run on the
//!   main thread, which is where the window host runs. A click opens the menu,
//!   as status items do there; there is no separate activation.
//! - Other targets have no backend: [`Tray::supported`] is `false` and
//!   showing reports [`TrayError::Unsupported`].

use std::fmt;
use std::sync::{Arc, Mutex};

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

/// The picture of a tray icon: straight (not premultiplied) RGBA rows, top
/// row first. Systems scale it to their tray size; 32 × 32 or 64 × 64 look
/// sharp almost everywhere.
#[derive(Clone, PartialEq, Eq)]
pub struct TrayImage {
    width: u32,
    height: u32,
    rgba: Arc<[u8]>,
}

impl TrayImage {
    /// A picture from `width × height × 4` bytes of RGBA. `None` when the
    /// length does not match or a side is 0 or above 1024.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let sides = 1..=1024;
        if !sides.contains(&width) || !sides.contains(&height) {
            return None;
        }
        if rgba.len() != width as usize * height as usize * 4 {
            return None;
        }
        Some(Self {
            width,
            height,
            rgba: rgba.into(),
        })
    }

    /// A picture from PNG bytes. `None` when they do not decode or the size
    /// is out of range.
    pub fn from_png(png: &[u8]) -> Option<Self> {
        let decoded = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
        let rgba = decoded.to_rgba8();
        let (width, height) = rgba.dimensions();
        Self::from_rgba(width, height, rgba.into_raw())
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The RGBA bytes, row by row.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The pixels as ARGB32 in network byte order, the StatusNotifierItem
    /// pixmap format.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn argb_be(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rgba.len());
        for px in self.rgba.chunks_exact(4) {
            out.extend_from_slice(&[px[3], px[0], px[1], px[2]]);
        }
        out
    }

    /// The pixels as premultiplied BGRA, the Windows DIB and Core Graphics
    /// little-endian format.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub(crate) fn bgra_premultiplied(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rgba.len());
        for px in self.rgba.chunks_exact(4) {
            let a = u16::from(px[3]);
            let mul = |c: u8| ((u16::from(c) * a + 127) / 255) as u8;
            out.extend_from_slice(&[mul(px[2]), mul(px[1]), mul(px[0]), px[3]]);
        }
        out
    }
}

impl fmt::Debug for TrayImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TrayImage({}x{})", self.width, self.height)
    }
}

/// One entry of a tray menu that does something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayAction {
    id: String,
    label: String,
    enabled: bool,
    checked: Option<bool>,
}

impl TrayAction {
    /// An enabled entry named `id`, shown as `label`. The label is plain
    /// text: underscores and ampersands show as they are.
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            enabled: true,
            checked: None,
        }
    }

    /// Greys the entry out when `false`; choosing it then does nothing.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Gives the entry a check mark, set or not. Choosing it reports the
    /// entry; the app sets the new state with [`Tray::update`].
    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// `None` for an entry without a check mark.
    pub fn checked_state(&self) -> Option<bool> {
        self.checked
    }
}

/// One line of a tray menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayItem {
    Action(TrayAction),
    /// A line between groups of entries.
    Separator,
    /// An entry that opens a nested menu.
    Submenu {
        label: String,
        items: Vec<TrayItem>,
    },
}

impl From<TrayAction> for TrayItem {
    fn from(action: TrayAction) -> Self {
        Self::Action(action)
    }
}

/// What a tray icon shows: picture, tooltip and menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayIcon {
    id: String,
    tooltip: String,
    image: TrayImage,
    menu: Vec<TrayItem>,
}

impl TrayIcon {
    /// An icon with this picture and no menu. `id` is a stable ASCII name
    /// for the app, such as its app id; Linux desktops remember the icon's
    /// place and visibility by it.
    pub fn new(id: impl Into<String>, image: TrayImage) -> Self {
        Self {
            id: id.into(),
            tooltip: String::new(),
            image,
            menu: Vec::new(),
        }
    }

    /// The text shown when the pointer rests on the icon, also its
    /// accessible name.
    #[must_use]
    pub fn tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = tooltip.into();
        self
    }

    /// Adds an entry to the end of the menu.
    #[must_use]
    pub fn item(mut self, item: impl Into<TrayItem>) -> Self {
        self.menu.push(item.into());
        self
    }

    /// Replaces the whole menu.
    #[must_use]
    pub fn menu(mut self, menu: Vec<TrayItem>) -> Self {
        self.menu = menu;
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn tooltip_text(&self) -> &str {
        &self.tooltip
    }

    pub fn image(&self) -> &TrayImage {
        &self.image
    }

    pub fn items(&self) -> &[TrayItem] {
        &self.menu
    }

    /// The action with this id anywhere in the menu.
    pub fn find_action(&self, id: &str) -> Option<&TrayAction> {
        fn find<'a>(items: &'a [TrayItem], id: &str) -> Option<&'a TrayAction> {
            items.iter().find_map(|item| match item {
                TrayItem::Action(action) if action.id == id => Some(action),
                TrayItem::Submenu { items, .. } => find(items, id),
                _ => None,
            })
        }
        find(&self.menu, id)
    }
}

/// Why a tray icon is not showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayError {
    /// This target has no tray backend.
    Unsupported,
    /// The desktop shows no tray icons: on Linux no StatusNotifierWatcher
    /// runs, as on GNOME without the AppIndicator extension.
    NoHost,
    /// The system reported something else.
    Platform(String),
}

impl fmt::Display for TrayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("tray icons are not supported on this target"),
            Self::NoHost => f.write_str("the desktop shows no tray icons"),
            Self::Platform(why) => write!(f, "the tray icon failed: {why}"),
        }
    }
}

impl std::error::Error for TrayError {}

/// What a tray backend reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// The user clicked the icon itself: a left click on Windows and on most
    /// Linux trays. Apps usually show their window.
    Activated,
    /// The user chose the menu entry with this id.
    Item(String),
    /// The icon could not be shown, or stopped showing.
    Failed(TrayError),
}

/// The channel from a backend to the app. Backends hold it in an `Arc`.
pub(crate) struct Sink {
    on_event: Mutex<Box<dyn FnMut(TrayEvent) + Send>>,
}

#[cfg_attr(
    not(any(target_os = "linux", target_os = "windows", target_os = "macos")),
    allow(dead_code)
)]
impl Sink {
    fn emit(&self, event: TrayEvent) {
        if let Ok(mut on_event) = self.on_event.lock() {
            on_event(event);
        }
    }

    // A macOS status item opens its menu on a click and never activates.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn activated(&self) {
        self.emit(TrayEvent::Activated);
    }

    pub(crate) fn item(&self, id: &str) {
        self.emit(TrayEvent::Item(id.to_owned()));
    }

    pub(crate) fn failed(&self, error: TrayError) {
        self.emit(TrayEvent::Failed(error));
    }
}

/// A tray icon on screen. Dropping it takes the icon down.
pub struct Tray {
    /// `None` for an icon that never reaches the system ([`Tray::inert`]).
    session: Option<imp::Session>,
}

impl Tray {
    /// Whether this target has a tray backend at all. It says nothing about
    /// whether the desktop shows tray icons.
    pub fn supported() -> bool {
        imp::SUPPORTED
    }

    /// Puts `icon` in the tray and returns at once.
    ///
    /// `on_event` receives clicks and chosen entries from a thread the
    /// backend owns, or [`TrayEvent::Failed`] when the icon cannot show. On a
    /// target without a backend it gets [`TrayError::Unsupported`] before this
    /// call returns. On macOS the call, [`Tray::update`] and the drop must
    /// happen on the main thread, and `on_event` runs there.
    pub fn show(icon: &TrayIcon, on_event: impl FnMut(TrayEvent) + Send + 'static) -> Self {
        let sink = Arc::new(Sink {
            on_event: Mutex::new(Box::new(on_event)),
        });
        Self {
            session: Some(imp::start(icon, sink)),
        }
    }

    /// A tray that shows nothing and reports nothing, for tests of code that
    /// keeps a [`Tray`].
    pub fn inert() -> Self {
        Self { session: None }
    }

    /// Shows `icon` in place of the earlier one: picture, tooltip and menu.
    pub fn update(&mut self, icon: &TrayIcon) {
        if let Some(session) = &mut self.session {
            session.update(icon);
        }
    }
}

impl fmt::Debug for Tray {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tray").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> TrayImage {
        TrayImage::from_rgba(1, 2, vec![255, 0, 0, 255, 0, 0, 255, 128]).unwrap()
    }

    #[test]
    fn an_image_needs_matching_bytes_and_a_sane_size() {
        assert!(TrayImage::from_rgba(2, 2, vec![0; 16]).is_some());
        assert!(TrayImage::from_rgba(2, 2, vec![0; 15]).is_none());
        assert!(TrayImage::from_rgba(0, 0, Vec::new()).is_none());
        assert!(TrayImage::from_rgba(2000, 1, vec![0; 8000]).is_none());
        assert!(TrayImage::from_png(b"not a png").is_none());
    }

    #[test]
    fn pixel_formats_reorder_and_premultiply() {
        let image = image();
        assert_eq!(image.argb_be(), vec![255, 255, 0, 0, 128, 0, 0, 255]);
        // Red stays red at full alpha; half-transparent blue halves.
        assert_eq!(
            image.bgra_premultiplied(),
            vec![0, 0, 255, 255, 128, 0, 0, 128]
        );
    }

    #[test]
    fn find_action_looks_into_submenus() {
        let icon = TrayIcon::new("app", image())
            .tooltip("App")
            .item(TrayAction::new("open", "Open"))
            .item(TrayItem::Separator)
            .item(TrayItem::Submenu {
                label: "More".into(),
                items: vec![TrayAction::new("mute", "Mute").checked(true).into()],
            });
        assert_eq!(icon.find_action("open").unwrap().label(), "Open");
        assert_eq!(
            icon.find_action("mute").unwrap().checked_state(),
            Some(true)
        );
        assert!(icon.find_action("gone").is_none());
        assert_eq!(icon.tooltip_text(), "App");
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    #[test]
    fn unsupported_targets_report_it_before_returning() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let _tray = Tray::show(&TrayIcon::new("app", image()), {
            let seen = seen.clone();
            move |event| seen.lock().unwrap().push(event)
        });
        assert!(!Tray::supported());
        assert_eq!(
            *seen.lock().unwrap(),
            vec![TrayEvent::Failed(TrayError::Unsupported)]
        );
    }
}
