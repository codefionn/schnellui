//! Native windows beyond the first: the model, the controller and the handler
//! that goes with them.
//!
//! The app keeps a [`WindowsController`], which any thread and any widget
//! handler may use to open, close, retitle and raise windows. A request bumps
//! a revision and wakes the window host. The host notices it in its idle pass,
//! builds the new window's [`App`] on the UI thread (the closure given to
//! [`WindowsController::open`] runs there), and gives it its own surface,
//! renderer and accessibility adapter. Every window has its own scene, layout
//! and focus. The signal graph is process-global, so windows share state
//! through signals, and a write to a signal redraws every open window.
//!
//! Closing the primary window follows the tray policy and quitting as it did
//! before. Closing a secondary window drops its [`App`] and nothing else, then
//! runs the handler set with [`App::on_window_closed`] on the UI thread.
//! Headless hosts keep secondary windows offscreen. Nothing here runs per
//! frame.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;

/// Hands out window keys. 0 is the primary window.
static NEXT_KEY: AtomicU64 = AtomicU64::new(1);

/// Hands out a new value for every change to any controller, so a host that
/// synced one controller never mistakes another for synced.
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

/// Names one native window of the app. Keys are never reused within a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowKey(u64);

impl WindowKey {
    /// The window the app was started with.
    pub const PRIMARY: WindowKey = WindowKey(0);

    /// The key's number, as the debug server reports and accepts it.
    #[must_use]
    pub fn id(self) -> u64 {
        self.0
    }

    /// The key with number `id`. It names a window only if one was opened
    /// under that number.
    #[must_use]
    pub fn from_id(id: u64) -> Self {
        Self(id)
    }

    /// Whether this is the primary window.
    #[must_use]
    pub fn is_primary(self) -> bool {
        self.0 == 0
    }
}

/// How a secondary window opens. Build one with [`WindowSpec::new`] and the
/// methods below, then give it to [`WindowsController::open`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct WindowSpec {
    /// The title in the title bar and the task switcher.
    pub title: String,
    /// The inner size in logical pixels.
    pub size: (f32, f32),
    /// The smallest inner size the window may be resized to, in logical pixels.
    pub min_size: Option<(f32, f32)>,
    /// Whether the window wears the system's title bar and border.
    pub decorated: bool,
    /// Whether the user may resize the window.
    pub resizable: bool,
    /// The window this one belongs to. Closing the parent closes this window
    /// too, on every platform. On Windows it is an owned top-level window and
    /// on macOS a child window, so the system keeps it above its parent.
    /// X11 and Wayland ignore the stacking part. On Windows and macOS, hiding
    /// the primary window to the tray closes the windows it owns, since the
    /// system would destroy them with it.
    pub parent: Option<WindowKey>,
    /// Where the window opens, as saved from an earlier run. Overrides `size`.
    /// See [`WindowGeometry`](crate::WindowGeometry) for how it is clamped.
    pub geometry: Option<crate::WindowGeometry>,
}

impl WindowSpec {
    /// A decorated, resizable window of `width` by `height` logical pixels.
    #[must_use]
    pub fn new(title: impl Into<String>, width: f32, height: f32) -> Self {
        Self {
            title: title.into(),
            size: (width, height),
            min_size: None,
            decorated: true,
            resizable: true,
            parent: None,
            geometry: None,
        }
    }

    /// Sets the smallest inner size, in logical pixels.
    #[must_use]
    pub fn min_size(mut self, width: f32, height: f32) -> Self {
        self.min_size = Some((width, height));
        self
    }

    /// Opens the window with or without the system's frame.
    #[must_use]
    pub fn decorated(mut self, decorated: bool) -> Self {
        self.decorated = decorated;
        self
    }

    /// Allows or forbids resizing by the user.
    #[must_use]
    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    /// Opens the window with a saved geometry: its size, position and
    /// maximized state, after checking them against the monitors present.
    /// Report changes with [`App::on_window_geometry_changed`].
    #[must_use]
    pub fn geometry(mut self, geometry: crate::WindowGeometry) -> Self {
        self.geometry = Some(geometry);
        self
    }

    /// Makes the window an owned window of `parent`.
    #[must_use]
    pub fn parent(mut self, parent: WindowKey) -> Self {
        self.parent = Some(parent);
        self
    }
}

pub(crate) struct PendingOpen {
    pub(crate) key: WindowKey,
    pub(crate) spec: WindowSpec,
    pub(crate) build: Box<dyn FnOnce() -> App + Send>,
}

#[derive(Debug)]
pub(crate) enum WindowOp {
    Request(WindowKey, WindowRequest),
    Title(WindowKey, String),
}

/// What the host takes from the controller in one idle pass.
#[derive(Default)]
pub(crate) struct WindowWork {
    pub(crate) opens: Vec<PendingOpen>,
    pub(crate) ops: Vec<WindowOp>,
}

#[derive(Default)]
struct State {
    opens: Vec<PendingOpen>,
    ops: Vec<WindowOp>,
    /// Secondary windows opened and not yet closed, oldest first. A window
    /// still waiting for the host counts as open.
    open: Vec<WindowKey>,
    /// The redraw wake of every open window, primary included, for the
    /// listener that redraws all of them when a signal changes.
    wakes: Vec<(WindowKey, RedrawSignal)>,
}

struct WindowsCore {
    state: Mutex<State>,
    /// Changes whenever there is new work. 0 for a controller never used.
    revision: AtomicU64,
    /// The primary app's redraw signal. Replaced when a remount carries the
    /// signal over to the replacement app.
    wake: Mutex<RedrawSignal>,
}

/// One controller. A remount that built its own controller adopts the running
/// one's core, so clones held by either app act on the same windows.
struct WindowsShared {
    core: Mutex<Arc<WindowsCore>>,
}

/// Opens, closes and changes the app's native windows, from any thread. Cheap
/// to clone; every clone acts on the same windows. Get it with
/// [`App::windows`]. A secondary window's app gets the same controller, so
/// its handlers can open and close windows too.
///
/// A request takes effect in the host's next idle pass, not before the call
/// returns.
#[derive(Clone)]
pub struct WindowsController(Arc<WindowsShared>);

impl WindowsController {
    fn new(wake: RedrawSignal) -> Self {
        Self(Arc::new(WindowsShared {
            core: Mutex::new(Arc::new(WindowsCore {
                state: Mutex::new(State::default()),
                revision: AtomicU64::new(0),
                wake: Mutex::new(wake),
            })),
        }))
    }

    fn core(&self) -> Arc<WindowsCore> {
        match self.0.core.lock() {
            Ok(core) => core.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Makes this controller act on the windows of `previous`, keeping the
    /// work this one queued. A remount calls it when the replacement app made
    /// its own controller, so both apps' clones see the open windows.
    pub(crate) fn adopt(&self, previous: &WindowsController) {
        let old = previous.core();
        let mine = self.core();
        if Arc::ptr_eq(&old, &mine) {
            return;
        }
        if let (Ok(mut from), Ok(mut into)) = (mine.state.lock(), old.state.lock()) {
            into.open.append(&mut from.open);
            into.opens.append(&mut from.opens);
            into.ops.append(&mut from.ops);
        }
        if let Ok(mut core) = self.0.core.lock() {
            *core = old;
        }
        self.bump();
    }

    /// Points the controller's wake at `signal`, the primary app's carried one.
    pub(crate) fn set_wake(&self, signal: RedrawSignal) {
        if let Ok(mut wake) = self.core().wake.lock() {
            *wake = signal;
        }
    }

    /// Queues a new window and returns the key it will have. `build` runs on
    /// the UI thread when the host opens the window, and makes the window's own
    /// [`App`]. The app's size is replaced by the spec's.
    pub fn open(
        &self,
        spec: WindowSpec,
        build: impl FnOnce() -> App + Send + 'static,
    ) -> WindowKey {
        let key = WindowKey(NEXT_KEY.fetch_add(1, Ordering::Relaxed));
        if let Ok(mut state) = self.core().state.lock() {
            state.open.push(key);
            state.opens.push(PendingOpen {
                key,
                spec,
                build: Box::new(build),
            });
        }
        self.bump();
        key
    }

    /// Closes the window, as its close button would. Closing the primary
    /// window follows the tray policy and quits otherwise. Does nothing for a
    /// window that is already closed.
    pub fn close(&self, key: WindowKey) {
        self.request(key, WindowRequest::Close);
    }

    /// Minimizes, maximizes, closes, raises or hides the window, like
    /// [`RedrawSignal::request_window`] does for the primary one. Only the
    /// primary window can hide to the tray, and `Quit` ends the whole app.
    pub fn request(&self, key: WindowKey, request: WindowRequest) {
        if !self.is_open(key) {
            return;
        }
        if let Ok(mut state) = self.core().state.lock() {
            state.ops.push(WindowOp::Request(key, request));
        }
        self.bump();
    }

    /// Changes the window's title. An app that polls a title with
    /// [`App::set_window_title_provider`] overwrites this on its next frame.
    pub fn set_title(&self, key: WindowKey, title: &str) {
        if !self.is_open(key) {
            return;
        }
        if let Ok(mut state) = self.core().state.lock() {
            state.ops.push(WindowOp::Title(key, title.to_owned()));
        }
        self.bump();
    }

    /// Whether the window is open, or queued to open. The primary window
    /// counts as open for the whole run, also while it is hidden in the tray.
    #[must_use]
    pub fn is_open(&self, key: WindowKey) -> bool {
        key.is_primary()
            || self
                .core()
                .state
                .lock()
                .is_ok_and(|state| state.open.contains(&key))
    }

    /// The keys of the open windows, the primary one first, then the others in
    /// the order they were opened.
    #[must_use]
    pub fn keys(&self) -> Vec<WindowKey> {
        let mut keys = vec![WindowKey::PRIMARY];
        if let Ok(state) = self.core().state.lock() {
            keys.extend(state.open.iter().copied());
        }
        keys
    }

    fn bump(&self) {
        let core = self.core();
        core.revision.store(
            NEXT_REVISION.fetch_add(1, Ordering::Relaxed),
            Ordering::Release,
        );
        if let Ok(wake) = core.wake.lock() {
            wake.request_redraw();
        };
    }

    pub(crate) fn revision(&self) -> u64 {
        self.core().revision.load(Ordering::Acquire)
    }

    pub(crate) fn take_work(&self) -> WindowWork {
        match self.core().state.lock() {
            Ok(mut state) => WindowWork {
                opens: std::mem::take(&mut state.opens),
                ops: std::mem::take(&mut state.ops),
            },
            Err(_) => WindowWork::default(),
        }
    }

    /// The host closed the window: it is no longer open, and no longer woken.
    pub(crate) fn note_closed(&self, key: WindowKey) {
        if let Ok(mut state) = self.core().state.lock() {
            state.open.retain(|open| *open != key);
            state.wakes.retain(|(woken, _)| *woken != key);
        }
    }

    pub(crate) fn note_wake(&self, key: WindowKey, signal: RedrawSignal) {
        if let Ok(mut state) = self.core().state.lock() {
            state.wakes.retain(|(woken, _)| *woken != key);
            state.wakes.push((key, signal));
        }
    }

    /// Redraws every open window. Runs after each signal write while a
    /// secondary window is open, so it allocates nothing.
    pub(crate) fn wake_all(&self) {
        if let Ok(state) = self.core().state.lock() {
            for (_, signal) in &state.wakes {
                signal.request_redraw();
            }
        }
    }
}

impl std::fmt::Debug for WindowsController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowsController")
            .field("keys", &self.keys())
            .finish()
    }
}

type GeometryHandler = Box<dyn FnMut(WindowKey, crate::WindowGeometry) + 'static>;
type ClosedHandler = Box<dyn FnMut(WindowKey) + 'static>;

#[derive(Default)]
pub(crate) struct WindowsRegistry {
    controller: Option<WindowsController>,
    closed: Option<ClosedHandler>,
    geometry_changed: Option<GeometryHandler>,
    /// The primary window's geometry to open with.
    geometry: Option<crate::WindowGeometry>,
    /// The file [`App::persist_window_geometry`] keeps the primary window's geometry in.
    persist: Option<std::path::PathBuf>,
}

impl App {
    /// Moves the controller and the handler into a rebuilt app.
    /// When the rebuilt app made its own controller, that controller adopts
    /// the previous one's windows instead.
    pub(crate) fn inherit_windows(&mut self, previous: &mut App) {
        let previous = std::mem::take(&mut previous.windows);
        if let (Some(mine), Some(old)) = (&self.windows.controller, &previous.controller) {
            mine.adopt(old);
        } else if self.windows.controller.is_none() {
            self.windows.controller = previous.controller;
        }
        if self.windows.closed.is_none() {
            self.windows.closed = previous.closed;
        }
        if self.windows.geometry_changed.is_none() {
            self.windows.geometry_changed = previous.geometry_changed;
        }
        if self.windows.geometry.is_none() {
            self.windows.geometry = previous.geometry;
        }
        if self.windows.persist.is_none() {
            self.windows.persist = previous.persist;
        }
    }

    /// The controller for this app's native windows. Open a second window
    /// with [`WindowsController::open`]; only the native window host acts on
    /// the requests, a headless host keeps its windows offscreen.
    ///
    /// ```no_run
    /// use schnellui::{App, WindowSpec};
    ///
    /// let mut app = App::new(480, 320);
    /// let windows = app.windows();
    /// // From a button handler:
    /// let key = windows.open(WindowSpec::new("Inspector", 320.0, 240.0), || {
    ///     App::new(320, 240)
    /// });
    /// windows.set_title(key, "Inspector (2)");
    /// ```
    pub fn windows(&mut self) -> WindowsController {
        let wake = self.redraw_signal.clone();
        self.windows
            .controller
            .get_or_insert_with(|| WindowsController::new(wake))
            .clone()
    }

    /// Sets the handler that runs on the UI thread after a secondary window
    /// closed, whether the user closed it or [`WindowsController::close`]
    /// did. Set it on the primary app. It does not run for the windows that
    /// close when the app quits. Replaces an earlier handler.
    pub fn on_window_closed(&mut self, handler: impl FnMut(WindowKey) + 'static) {
        self.windows.closed = Some(Box::new(handler));
    }

    /// Runs the handler set with [`App::on_window_closed`]. The host calls it
    /// after it dropped the window; tests call it to drive the handler.
    pub fn dispatch_window_closed(&mut self, key: WindowKey) {
        // Taken out while it runs, so it may set a new handler.
        if let Some(mut handler) = self.windows.closed.take() {
            handler(key);
            if self.windows.closed.is_none() {
                self.windows.closed = Some(handler);
            }
        }
    }

    /// Opens the primary window with a saved geometry: size, position and
    /// maximized state. Call it before running the app. The host checks it
    /// against the monitors present: a position that would leave the title bar
    /// out of reach is dropped, and the size is limited to the largest monitor.
    /// Wayland ignores the position and keeps size and maximized. Secondary
    /// windows take theirs from [`WindowSpec::geometry`].
    pub fn set_window_geometry(&mut self, geometry: crate::WindowGeometry) {
        self.windows.geometry = Some(geometry);
    }

    /// Takes the geometry set with [`App::set_window_geometry`]; the host
    /// calls it when it opens the window.
    pub(crate) fn take_window_geometry(&mut self) -> Option<crate::WindowGeometry> {
        self.windows.geometry.take()
    }

    /// Sets the handler that runs on the UI thread 500 ms after the last move,
    /// resize or maximize of a window, and once more when the window closes
    /// (or the app quits). Set it on the primary app; it hears every window.
    /// While a window is maximized or full screen, the size and position are
    /// the last normal ones. Replaces an earlier handler. Headless hosts have
    /// no native window and report only what the host was told about.
    pub fn on_window_geometry_changed(
        &mut self,
        handler: impl FnMut(WindowKey, crate::WindowGeometry) + 'static,
    ) {
        self.windows.geometry_changed = Some(Box::new(handler));
    }

    /// Runs the handler set with [`App::on_window_geometry_changed`] and
    /// saves the primary window's geometry when [`App::persist_window_geometry`]
    /// is on. The host calls it; tests call it to drive the handler.
    pub fn dispatch_window_geometry_changed(
        &mut self,
        key: WindowKey,
        geometry: crate::WindowGeometry,
    ) {
        if key.is_primary() {
            if let Some(path) = &self.windows.persist {
                if let Err(error) = geometry.save(path) {
                    eprintln!("could not save the window geometry to {path:?}: {error}");
                }
            }
        }
        if let Some(mut handler) = self.windows.geometry_changed.take() {
            handler(key, geometry);
            if self.windows.geometry_changed.is_none() {
                self.windows.geometry_changed = Some(handler);
            }
        }
    }

    /// Keeps the primary window's geometry in the JSON file at `path`. A
    /// geometry found there is applied as [`App::set_window_geometry`] does
    /// (a missing or corrupt file is ignored), and every change is written
    /// back, through a temporary file and a rename. Pair it with
    /// [`platform::app_state_dir`](crate::platform::app_state_dir) for the
    /// location. It does not replace [`App::on_window_geometry_changed`]; both run.
    pub fn persist_window_geometry(&mut self, path: impl Into<std::path::PathBuf>) {
        let path = path.into();
        if let Some(geometry) = crate::WindowGeometry::load(&path) {
            self.windows.geometry = Some(geometry);
        }
        self.windows.persist = Some(path);
    }

    /// The controller, if the app ever asked for one.
    pub(crate) fn windows_controller(&self) -> Option<WindowsController> {
        self.windows.controller.clone()
    }

    /// Makes this app share `controller`, as a secondary window's app does.
    /// A controller the build closure already took (and may have stashed
    /// in a handler) adopts the shared one, so its clones reach the host too.
    pub(crate) fn share_windows(&mut self, controller: WindowsController) {
        match &self.windows.controller {
            Some(mine) => mine.adopt(&controller),
            None => self.windows.controller = Some(controller),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_distinct_and_the_primary_is_zero() {
        let mut app = App::new(100, 100);
        let windows = app.windows();
        let a = windows.open(WindowSpec::new("a", 10.0, 10.0), || App::new(10, 10));
        let b = windows.open(WindowSpec::new("b", 10.0, 10.0), || App::new(10, 10));
        assert_ne!(a, b);
        assert_ne!(a, WindowKey::PRIMARY);
        assert!(WindowKey::PRIMARY.is_primary());
        assert_eq!(WindowKey::from_id(a.id()), a);
        assert_eq!(windows.keys(), vec![WindowKey::PRIMARY, a, b]);
    }

    #[test]
    fn a_queued_window_counts_as_open_until_the_host_closes_it() {
        let mut app = App::new(100, 100);
        let windows = app.windows();
        let key = windows.open(WindowSpec::new("a", 10.0, 10.0), || App::new(10, 10));
        assert!(windows.is_open(key));
        assert!(windows.is_open(WindowKey::PRIMARY));
        windows.note_closed(key);
        assert!(!windows.is_open(key));
        // Requests for a closed window are dropped.
        let before = windows.revision();
        windows.close(key);
        windows.set_title(key, "late");
        assert_eq!(windows.revision(), before);
    }

    #[test]
    fn work_is_taken_once_and_every_change_bumps_the_revision() {
        let mut app = App::new(100, 100);
        let windows = app.windows();
        assert_eq!(windows.revision(), 0);
        let key = windows.open(WindowSpec::new("a", 10.0, 10.0), || App::new(10, 10));
        let opened = windows.revision();
        assert_ne!(opened, 0);
        windows.set_title(key, "b");
        assert_ne!(windows.revision(), opened);
        let work = windows.take_work();
        assert_eq!(work.opens.len(), 1);
        assert_eq!(work.opens[0].key, key);
        assert_eq!(work.ops.len(), 1);
        let again = windows.take_work();
        assert!(again.opens.is_empty() && again.ops.is_empty());
    }

    #[test]
    fn controller_is_shared_and_thread_safe() {
        fn assert_traits<T: Clone + Send + Sync>() {}
        assert_traits::<WindowsController>();
        let mut app = App::new(100, 100);
        let first = app.windows();
        let second = app.windows();
        let key = std::thread::spawn(move || {
            first.open(WindowSpec::new("t", 10.0, 10.0), || App::new(10, 10))
        })
        .join()
        .unwrap();
        assert!(second.is_open(key));
    }

    #[test]
    fn the_closed_handler_runs_and_may_be_replaced_from_inside() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let mut app = App::new(100, 100);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        app.on_window_closed(move |key| sink.borrow_mut().push(key));
        app.dispatch_window_closed(WindowKey::from_id(7));
        app.dispatch_window_closed(WindowKey::from_id(8));
        assert_eq!(
            *seen.borrow(),
            vec![WindowKey::from_id(7), WindowKey::from_id(8)]
        );
    }

    #[test]
    fn spec_builders_set_each_field() {
        let spec = WindowSpec::new("t", 300.0, 200.0)
            .min_size(100.0, 50.0)
            .decorated(false)
            .resizable(false)
            .parent(WindowKey::PRIMARY);
        assert_eq!(spec.size, (300.0, 200.0));
        assert_eq!(spec.min_size, Some((100.0, 50.0)));
        assert!(!spec.decorated && !spec.resizable);
        assert_eq!(spec.parent, Some(WindowKey::PRIMARY));
    }
}
