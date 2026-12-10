//! The system tray icon on the app: the model, the handler and the window
//! policy that goes with a tray (start hidden, close to the tray).
//!
//! The app keeps the [`TrayIcon`] it wants in a [`TrayController`], which
//! any thread may change: the menu of a tray usually mirrors state that
//! lives outside the UI tree. A change bumps a revision and wakes the window
//! host, which notices it in its idle pass, shows or updates the platform
//! icon and feeds clicks back through [`App::dispatch_tray_event`] on the UI
//! thread. Headless runs and tests never touch the platform. Nothing here runs
//! per frame.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::platform::{Tray, TrayError, TrayEvent, TrayIcon};

type TrayHandler = Box<dyn FnMut(TrayEvent) + 'static>;

/// Hands out a new value for every change to any controller, so a host that
/// synced one controller never mistakes another for synced.
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

struct TrayShared {
    icon: Mutex<Option<TrayIcon>>,
    /// Changes whenever the icon does. 0 for a controller never set.
    revision: AtomicU64,
    wake: RedrawSignal,
}

/// The tray icon an app wants, changeable from any thread. Cheap to clone;
/// every clone changes the same icon. Get it with [`App::tray`].
#[derive(Clone)]
pub struct TrayController(Arc<TrayShared>);

impl TrayController {
    fn new(wake: RedrawSignal) -> Self {
        Self(Arc::new(TrayShared {
            icon: Mutex::new(None),
            revision: AtomicU64::new(0),
            wake,
        }))
    }

    /// Shows `icon`, or changes the shown icon to it. Does nothing when it is
    /// the icon already set, so calling this after every state change costs a
    /// comparison.
    pub fn set(&self, icon: TrayIcon) {
        self.replace(Some(icon));
    }

    /// Takes the icon down.
    pub fn clear(&self) {
        self.replace(None);
    }

    /// The icon set now, if any.
    pub fn icon(&self) -> Option<TrayIcon> {
        self.0.icon.lock().ok().and_then(|icon| icon.clone())
    }

    fn replace(&self, next: Option<TrayIcon>) {
        let Ok(mut icon) = self.0.icon.lock() else {
            return;
        };
        if *icon == next {
            return;
        }
        *icon = next;
        self.0.revision.store(
            NEXT_REVISION.fetch_add(1, Ordering::Relaxed),
            Ordering::Release,
        );
        drop(icon);
        self.0.wake.request_redraw();
    }

    fn revision(&self) -> u64 {
        self.0.revision.load(Ordering::Acquire)
    }
}

impl std::fmt::Debug for TrayController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrayController")
            .field("icon", &self.icon())
            .finish()
    }
}

#[derive(Default)]
pub(crate) struct TrayRegistry {
    controller: Option<TrayController>,
    handler: Option<TrayHandler>,
    /// The revision the platform icon was last built for.
    synced: u64,
    /// The platform icon, once the window host showed one.
    session: Option<Tray>,
    /// Why the platform icon is not showing, after it reported so.
    error: Option<TrayError>,
    start_hidden: bool,
    close_to_tray: bool,
}

impl TrayRegistry {
    /// Whether the app never touched the tray.
    pub(crate) fn is_unused(&self) -> bool {
        self.controller.is_none()
            && self.handler.is_none()
            && !self.start_hidden
            && !self.close_to_tray
    }
}

impl App {
    /// Whether this target has a tray backend. It says nothing about whether
    /// the desktop shows tray icons; [`App::tray_error`] tells after the
    /// host tried.
    pub fn tray_supported() -> bool {
        Tray::supported()
    }

    /// The controller of this app's tray icon. Set an icon on it to show one;
    /// only the native window host passes it to the system.
    pub fn tray(&mut self) -> TrayController {
        let wake = self.redraw_signal.clone();
        self.tray
            .controller
            .get_or_insert_with(|| TrayController::new(wake))
            .clone()
    }

    /// Sets the handler for clicks on the icon and chosen menu entries,
    /// replacing an earlier one. It runs on the UI thread. A
    /// [`TrayEvent::Failed`] reaches it too; the host has already shown a
    /// window that started hidden by then.
    pub fn on_tray_event(&mut self, handler: impl FnMut(TrayEvent) + 'static) {
        self.tray.handler = Some(Box::new(handler));
    }

    /// Runs the tray handler with `event`, as the system would. Returns
    /// whether a handler ran. A menu entry that is not in the icon's menu, or
    /// is disabled, is not passed on. Tests and the debug server use this.
    pub fn dispatch_tray_event(&mut self, event: TrayEvent) -> bool {
        if let TrayEvent::Item(id) = &event {
            let enabled = self
                .tray
                .controller
                .as_ref()
                .and_then(TrayController::icon)
                .is_some_and(|icon| icon.find_action(id).is_some_and(|a| a.is_enabled()));
            if !enabled {
                return false;
            }
        }
        if let TrayEvent::Failed(error) = &event {
            self.tray.error = Some(error.clone());
        }
        match &mut self.tray.handler {
            Some(handler) => {
                handler(event);
                true
            }
            None => false,
        }
    }

    /// Why the platform icon is not showing, once the system said so.
    pub fn tray_error(&self) -> Option<&TrayError> {
        self.tray.error.as_ref()
    }

    /// Whether a platform tray icon is up and has not reported a failure.
    /// Only the native window host shows one.
    pub fn tray_shown(&self) -> bool {
        self.tray.session.is_some() && self.tray.error.is_none()
    }

    /// Asks the native window host to start without a window, in the tray.
    /// It does so only when this app sets a tray icon and the target has a
    /// tray backend; otherwise the window opens as usual. Should the icon fail
    /// to show, the host opens the window then. Show it later with
    /// [`RedrawSignal::request_window`] and [`WindowRequest::Show`].
    pub fn set_start_hidden(&mut self, hidden: bool) {
        self.tray.start_hidden = hidden;
    }

    /// Whether the window host should start without a window now: asked for,
    /// a tray icon set and a backend there to show it.
    pub(crate) fn starts_hidden(&self) -> bool {
        self.tray.start_hidden
            && Tray::supported()
            && self.tray.error.is_none()
            && self
                .tray
                .controller
                .as_ref()
                .is_some_and(|c| c.icon().is_some())
    }

    /// While a tray icon shows, closing the window hides it to the tray
    /// instead of ending the app. Without an icon on screen closing ends the
    /// app as before. End it from the tray with [`WindowRequest::Quit`].
    pub fn set_close_to_tray(&mut self, close_to_tray: bool) {
        self.tray.close_to_tray = close_to_tray;
    }

    /// Whether closing the window hides it now instead of ending the app.
    pub(crate) fn closes_to_tray(&self) -> bool {
        self.tray.close_to_tray && self.tray_shown()
    }

    /// Whether the icon changed since the host last gave it to the platform.
    pub(crate) fn tray_stale(&self) -> bool {
        self.tray
            .controller
            .as_ref()
            .is_some_and(|c| c.revision() != self.tray.synced)
    }

    /// Shows, updates or takes down the platform icon for the current model.
    /// `show` starts a new platform icon.
    pub(crate) fn sync_tray_session(&mut self, show: impl FnOnce(&TrayIcon) -> Tray) {
        let Some(controller) = self.tray.controller.clone() else {
            return;
        };
        let registry = &mut self.tray;
        registry.synced = controller.revision();
        match (controller.icon(), registry.session.as_mut()) {
            (None, _) => {
                registry.session = None;
                registry.error = None;
            }
            (Some(icon), Some(session)) => session.update(&icon),
            (Some(icon), None) => {
                registry.error = None;
                registry.session = Some(show(&icon));
            }
        }
    }

    /// Moves the controller, handler, platform icon and window policy into a
    /// rebuilt app.
    pub(crate) fn inherit_tray(&mut self, previous: &mut App) {
        self.tray = std::mem::take(&mut previous.tray);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{TrayAction, TrayImage};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn icon(muted: bool) -> TrayIcon {
        let image = TrayImage::from_rgba(1, 1, vec![0; 4]).unwrap();
        TrayIcon::new("app", image)
            .item(TrayAction::new("open", "Open"))
            .item(TrayAction::new("mute", "Mute").checked(muted))
            .item(TrayAction::new("off", "Off").enabled(false))
    }

    fn recorded(app: &mut App) -> Rc<RefCell<Vec<TrayEvent>>> {
        let seen = Rc::new(RefCell::new(Vec::new()));
        app.on_tray_event({
            let seen = seen.clone();
            move |event| seen.borrow_mut().push(event)
        });
        seen
    }

    #[test]
    fn setting_the_same_icon_twice_is_one_change() {
        let mut app = App::new(64, 64);
        assert!(!app.tray_stale());
        let tray = app.tray();
        tray.set(icon(false));
        assert!(app.tray_stale());
        let mut shown = 0;
        app.sync_tray_session(|_| {
            shown += 1;
            Tray::inert()
        });
        assert_eq!(shown, 1);
        assert!(!app.tray_stale());
        tray.set(icon(false));
        assert!(!app.tray_stale(), "an equal icon is not a change");
        tray.set(icon(true));
        assert!(app.tray_stale());
        app.sync_tray_session(|_| panic!("a shown icon is updated, not shown again"));
        tray.clear();
        assert!(app.tray_stale());
        app.sync_tray_session(|_| panic!("a cleared icon is not shown"));
        assert!(!app.tray_shown());
    }

    #[test]
    fn dispatch_passes_clicks_and_enabled_entries_only() {
        let mut app = App::new(64, 64);
        app.tray().set(icon(false));
        let seen = recorded(&mut app);
        assert!(app.dispatch_tray_event(TrayEvent::Activated));
        assert!(app.dispatch_tray_event(TrayEvent::Item("mute".into())));
        assert!(!app.dispatch_tray_event(TrayEvent::Item("off".into())));
        assert!(!app.dispatch_tray_event(TrayEvent::Item("gone".into())));
        assert_eq!(
            *seen.borrow(),
            vec![TrayEvent::Activated, TrayEvent::Item("mute".into())]
        );
    }

    #[test]
    fn a_failure_is_kept_and_stops_hiding() {
        let mut app = App::new(64, 64);
        app.tray().set(icon(false));
        app.set_start_hidden(true);
        app.set_close_to_tray(true);
        assert_eq!(app.starts_hidden(), Tray::supported());
        let _seen = recorded(&mut app);
        app.dispatch_tray_event(TrayEvent::Failed(TrayError::NoHost));
        assert_eq!(app.tray_error(), Some(&TrayError::NoHost));
        assert!(!app.starts_hidden());
        assert!(!app.closes_to_tray());
    }

    #[test]
    fn start_hidden_needs_an_icon() {
        let mut app = App::new(64, 64);
        app.set_start_hidden(true);
        assert!(!app.starts_hidden());
    }

    #[test]
    fn a_rebuilt_app_inherits_the_tray() {
        let mut old = App::new(64, 64);
        let tray = old.tray();
        tray.set(icon(false));
        old.set_close_to_tray(true);
        let seen = recorded(&mut old);
        let mut new = App::new(64, 64);
        new.inherit_tray(&mut old);
        assert!(new.dispatch_tray_event(TrayEvent::Activated));
        assert_eq!(seen.borrow().len(), 1);
        assert_eq!(new.tray().icon(), Some(icon(false)));
        assert!(new.tray.close_to_tray);
        assert!(old.tray.is_unused());
    }
}
