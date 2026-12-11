//! Platform information used by UI hosts.
//!
//! [`PlatformPreferences`] is an immutable snapshot: it hides platform portals,
//! native accessibility calls, locale environment conventions, and their failure
//! modes behind one small interface. Missing values are intentional; policy such
//! as choosing a fallback theme or font belongs to the UI using the snapshot.
//!
//! [`watch_preferences`] reports the subset of preferences for which a target has
//! a practical change notification. [`SystemClipboard`] separately wraps the
//! stateful native clipboard and opens it only on first use. [`pick_folder`]
//! shows the native folder chooser off the UI thread, and [`FileDialog`] shows
//! the native open and save dialogs the same way (on macOS from the main
//! thread only).
//!
//! [`GlobalShortcuts`] registers system-wide keyboard shortcuts that fire while
//! the app's window is unfocused: the XDG portal on Linux, `RegisterHotKey` on
//! Windows, Carbon hot keys on macOS. Call [`set_app_id`] first on Linux.
//!
//! [`windows_always_undecorated`] says whether the window system leaves windows
//! without a title bar, as GNOME on Wayland does.
//!
//! [`GlobalMenu`] asks the system to show a menu bar outside the window, where
//! the system has one (macOS). [`GlobalMenu::supported`] says whether it does;
//! schnellui never draws a menu bar in the window.
//!
//! [`attach_parent_console`] and [`own_console`] give an app built as a
//! Windows GUI program the console of the terminal that started it, or one
//! of its own.
//!
//! [`Tray`] puts an icon with a menu in the system tray: a
//! StatusNotifierItem on Linux, the notification area on Windows, a status
//! item on macOS.
//!
//! [`JumpList`] fills the menu of the app's taskbar button (a jump list on
//! Windows) or dock icon (macOS). [`claim_instance`] keeps one running copy
//! per user: a later start hands its arguments, such as a jump list task, to
//! the first.
//!
//! [`WindowGeometry`] is where a window sits, for saving between runs.
//! [`clamp_geometry`] checks a saved one against the monitors that exist now,
//! and [`app_state_dir`] names the directory to keep it in.
//!
//! [`open_uri`] opens a link with the default app, [`open_path`] opens a file or
//! folder, and [`reveal_path`] shows it in the file manager. Links are checked
//! against a short scheme allow-list first.
//!
//! [`notify_ready`] tells a systemd unit of `Type=notify` that the app has
//! started. The windowed host sends it after the first frame.

mod app_id;
mod clipboard;
mod console;
mod decorations;
mod file_dialog;
mod folder_picker;
mod global_menu;
mod global_shortcuts;
mod instance;
mod jump_list;
mod open;
mod os;
mod preferences;
mod ready;
mod tray;
mod window_geometry;

pub use app_id::{app_id, app_state_dir, is_valid_app_id, portal_app_id, set_app_id, AppIdError};
pub use clipboard::{ClipboardError, ClipboardImage, SystemClipboard};
pub use console::{attach_parent_console, own_console};
pub use decorations::windows_always_undecorated;
pub use file_dialog::{FileDialog, FileFilter, FilterError};
pub use folder_picker::pick_folder;
pub use global_menu::{
    key_equivalent, GlobalMenu, GlobalMenuError, GlobalMenuEvent, KeyEquivalent, Menu, MenuAction,
    MenuBar, MenuItem, StandardItem,
};
pub use global_shortcuts::{
    GlobalShortcut, GlobalShortcutBinding, GlobalShortcutError, GlobalShortcutEvent,
    GlobalShortcutPhase, GlobalShortcuts,
};
pub use instance::{
    claim_instance, InstanceClaim, InstanceClient, InstanceError, InstanceListener, InstanceServer,
};
pub use jump_list::{
    JumpCategory, JumpList, JumpListError, JumpListEvent, JumpListSession, JumpTask,
};
pub use open::{open_path, open_uri, open_uri_unchecked, reveal_path, OpenError};
pub use preferences::{
    watch_preferences, ColorScheme, Contrast, Locale, PlatformPreferences, PreferenceChange,
};
pub use ready::notify_ready;
pub use tray::{Tray, TrayAction, TrayError, TrayEvent, TrayIcon, TrayImage, TrayItem};
pub use window_geometry::{clamp_geometry, MonitorInfo, RestoredGeometry, WindowGeometry};
pub(crate) use window_geometry::{GeometryTracker, Observed};
