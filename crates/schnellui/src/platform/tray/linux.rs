//! A StatusNotifierItem with a dbusmenu, served by ksni on a thread of its
//! own.
//!
//! Registering talks to the session bus and may wait on the watcher, so it
//! runs on its own thread; until it is done, updates are kept and applied once
//! the item exists. A desktop without a watcher fails the registration; after
//! a few tries 2 s apart, for a panel that starts after the app, that becomes
//! [`TrayError::NoHost`]. A watcher that goes away later (a restarted
//! panel) is waited for: ksni registers again when it comes back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{MenuItem, ToolTip};

use super::{Sink, TrayError, TrayIcon, TrayItem};

pub(super) const SUPPORTED: bool = true;

/// What the session and the registering thread share.
struct Shared {
    /// The latest icon the app asked for.
    latest: Mutex<TrayIcon>,
    /// The running item, once registered.
    handle: Mutex<Option<Handle<Item>>>,
    /// The session was dropped: a registration that finishes late is undone.
    closed: AtomicBool,
}

pub(super) struct Session {
    shared: Arc<Shared>,
}

impl Session {
    pub(super) fn update(&mut self, icon: &TrayIcon) {
        if let Ok(mut latest) = self.shared.latest.lock() {
            latest.clone_from(icon);
        }
        // Not registered yet: the thread applies `latest` when it is.
        let handle = self.shared.handle.lock().ok().and_then(|h| h.clone());
        if let Some(handle) = handle {
            let icon = icon.clone();
            handle.update(move |item| item.icon = icon);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        if let Some(handle) = self.shared.handle.lock().ok().and_then(|mut h| h.take()) {
            // Not waited for: the item leaves the bus on the service thread.
            drop(handle.shutdown());
        }
    }
}

pub(super) fn start(icon: &TrayIcon, sink: Arc<Sink>) -> Session {
    let shared = Arc::new(Shared {
        latest: Mutex::new(icon.clone()),
        handle: Mutex::new(None),
        closed: AtomicBool::new(false),
    });
    let thread_shared = shared.clone();
    let spawned = std::thread::Builder::new()
        .name("schnellui-tray".into())
        .spawn({
            let sink = sink.clone();
            move || register(&thread_shared, sink)
        });
    if let Err(error) = spawned {
        sink.failed(TrayError::Platform(error.to_string()));
    }
    Session { shared }
}

/// How often registering is tried while no watcher answers. An app started at sign-in can
/// come up before the panel that hosts the watcher.
const ATTEMPTS: u32 = 5;
/// The wait between two tries.
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(2);

fn register(shared: &Shared, sink: Arc<Sink>) {
    // A sandbox (Flatpak) does not let the app own the item's bus name.
    let sandboxed = std::path::Path::new("/.flatpak-info").exists();
    let mut attempt = 1;
    let handle = loop {
        let Ok(icon) = shared.latest.lock().map(|icon| icon.clone()) else {
            return;
        };
        let item = Item {
            icon,
            sink: sink.clone(),
        };
        match item.disable_dbus_name(sandboxed).spawn() {
            Ok(handle) => break handle,
            Err(error) => {
                let error = failure(error);
                if error != TrayError::NoHost || attempt == ATTEMPTS {
                    sink.failed(error);
                    return;
                }
            }
        }
        std::thread::sleep(RETRY_AFTER);
        if shared.closed.load(Ordering::SeqCst) {
            return;
        }
        attempt += 1;
    };
    if shared.closed.load(Ordering::SeqCst) {
        drop(handle.shutdown());
        return;
    }
    // Apply what changed while registering.
    if let Ok(latest) = shared.latest.lock().map(|icon| icon.clone()) {
        handle.update(move |item| item.icon = latest);
    }
    if let Ok(mut slot) = shared.handle.lock() {
        *slot = Some(handle);
    }
}

fn failure(error: ksni::Error) -> TrayError {
    match error {
        ksni::Error::Watcher(_) | ksni::Error::WontShow => TrayError::NoHost,
        other => TrayError::Platform(other.to_string()),
    }
}

/// dbusmenu reads `_` as the mnemonic mark: double it to show it.
fn plain(label: &str) -> String {
    label.replace('_', "__")
}

struct Item {
    icon: TrayIcon,
    sink: Arc<Sink>,
}

impl Item {
    fn entries(&self, items: &[TrayItem]) -> Vec<MenuItem<Self>> {
        items
            .iter()
            .map(|item| match item {
                TrayItem::Separator => MenuItem::Separator,
                TrayItem::Submenu { label, items } => SubMenu {
                    label: plain(label),
                    submenu: self.entries(items),
                    ..Default::default()
                }
                .into(),
                TrayItem::Action(action) => {
                    let id = action.id().to_owned();
                    let activate = Box::new(move |item: &mut Self| item.sink.item(&id));
                    match action.checked_state() {
                        Some(checked) => CheckmarkItem {
                            label: plain(action.label()),
                            enabled: action.is_enabled(),
                            checked,
                            activate,
                            ..Default::default()
                        }
                        .into(),
                        None => StandardItem {
                            label: plain(action.label()),
                            enabled: action.is_enabled(),
                            activate,
                            ..Default::default()
                        }
                        .into(),
                    }
                }
            })
            .collect()
    }
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        self.icon.id().to_owned()
    }

    fn title(&self) -> String {
        self.icon.tooltip_text().to_owned()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.sink.activated();
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let image = self.icon.image();
        vec![ksni::Icon {
            width: image.width() as i32,
            height: image.height() as i32,
            data: image.argb_be(),
        }]
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: self.icon.tooltip_text().to_owned(),
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        self.entries(self.icon.items())
    }

    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        // Keep the item: ksni registers again when the panel comes back.
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{TrayAction, TrayImage};

    #[test]
    fn labels_keep_their_underscores() {
        assert_eq!(plain("voice_room"), "voice__room");
    }

    #[test]
    fn the_menu_maps_checks_separators_and_submenus() {
        let image = TrayImage::from_rgba(1, 1, vec![0; 4]).unwrap();
        let item = Item {
            icon: TrayIcon::new("app", image)
                .item(TrayAction::new("open", "Open"))
                .item(TrayItem::Separator)
                .item(TrayAction::new("mute", "Mute").checked(true).enabled(false))
                .item(TrayItem::Submenu {
                    label: "Rooms".into(),
                    items: vec![TrayAction::new("r", "a_b").into()],
                }),
            sink: Arc::new(Sink {
                on_event: Mutex::new(Box::new(|_| {})),
            }),
        };
        let menu = ksni::Tray::menu(&item);
        assert_eq!(menu.len(), 4);
        assert!(matches!(&menu[0], MenuItem::Standard(s) if s.label == "Open" && s.enabled));
        assert!(matches!(menu[1], MenuItem::Separator));
        assert!(matches!(&menu[2], MenuItem::Checkmark(c) if c.checked && !c.enabled));
        assert!(
            matches!(&menu[3], MenuItem::SubMenu(s) if matches!(&s.submenu[0], MenuItem::Standard(i) if i.label == "a__b"))
        );
    }
}
