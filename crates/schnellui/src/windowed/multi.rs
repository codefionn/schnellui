//! Secondary native windows in the host.
//!
//! The primary [`WindowedApp`] owns one more `WindowedApp` per secondary
//! window, each with its own [`App`], renderer, accessibility adapter and
//! input state. Window events route to the owner by `WindowId`, and a
//! secondary window's wakes carry its [`WindowKey`]. The primary-only parts
//! (tray, jump list, global shortcuts and menu, remount hooks, quitting) stay
//! on the primary window.
//!
//! The controller's work is taken in the idle pass, so nothing here runs per
//! frame.

use super::*;
use crate::app_windows::{PendingOpen, WindowOp, WindowsController};
use crate::{WindowKey, WindowSpec};
use schnellui::signal::{add_change_listener, remove_change_listener, ChangeListenerId};

/// What a window knows about its siblings and its own place among them.
pub(super) struct MultiWindow {
    /// `WindowKey::PRIMARY` for the window the app started with.
    pub(super) key: WindowKey,
    /// The secondary windows. Only the primary window has any.
    pub(super) children: Vec<WindowedApp>,
    /// How a worker reaches this host's loop; a child's signal wraps it with the child's key.
    pub(super) wake: Option<WakeTarget>,
    /// The controller revision whose work was taken last.
    synced: u64,
    /// A secondary window asked to close; the primary drops it at the next sweep.
    pub(super) close_requested: bool,
    /// The user may not resize the window.
    pub(super) fixed_size: bool,
    /// The window that owns this one, as the system names it. Set only on
    /// Windows and macOS, where the host makes it the window's owner.
    pub(super) parent: Option<winit::raw_window_handle::RawWindowHandle>,
    /// The window that owns this one. Closing it closes this one too.
    pub(super) owner: Option<WindowKey>,
    /// Redraws every window when a signal changes, while a secondary one is open.
    pub(super) listener: Option<ChangeListenerId>,
}

impl Default for MultiWindow {
    fn default() -> Self {
        Self {
            key: WindowKey::PRIMARY,
            children: Vec::new(),
            wake: None,
            synced: 0,
            close_requested: false,
            fixed_size: false,
            parent: None,
            owner: None,
            listener: None,
        }
    }
}

impl Drop for MultiWindow {
    fn drop(&mut self) {
        if let Some(listener) = self.listener.take() {
            remove_change_listener(listener);
        }
    }
}

impl WindowedApp {
    pub(super) fn is_secondary(&self) -> bool {
        !self.multi.key.is_primary()
    }

    /// The secondary window that owns the native window `id`.
    pub(super) fn child_for_window(&self, id: WindowId) -> Option<usize> {
        self.multi
            .children
            .iter()
            .position(|child| child.window.as_ref().is_some_and(|w| w.id() == id))
    }

    pub(super) fn child_for_key(&self, key: WindowKey) -> Option<usize> {
        self.multi
            .children
            .iter()
            .position(|child| child.multi.key == key)
    }

    /// Ends the app from the primary window, or closes a secondary window.
    pub(super) fn exit_or_close(&mut self, event_loop: &ActiveEventLoop) {
        if self.is_secondary() {
            self.multi.close_requested = true;
        } else {
            event_loop.exit();
        }
    }

    /// Takes what the controller queued: opens windows, applies requests and
    /// titles, and drops the windows that closed. A comparison of two integers
    /// when nothing changed. Returns `true` when a headless host (no
    /// `event_loop`) was asked to end the run.
    pub(super) fn sync_windows(&mut self, event_loop: Option<&ActiveEventLoop>) -> bool {
        if self.is_secondary() {
            return false;
        }
        let mut quit = false;
        if let Some(controller) = self.app.windows_controller() {
            let revision = controller.revision();
            if revision != self.multi.synced {
                self.multi.synced = revision;
                let work = controller.take_work();
                for pending in work.opens {
                    self.spawn_child(event_loop, pending, &controller);
                }
                for op in work.ops {
                    quit |= self.apply_window_op(event_loop, op);
                }
            }
        }
        self.sweep_children();
        quit
    }

    fn apply_window_op(&mut self, event_loop: Option<&ActiveEventLoop>, op: WindowOp) -> bool {
        match op {
            WindowOp::Request(key, request) if key.is_primary() => match event_loop {
                Some(event_loop) => {
                    self.apply_window_request(event_loop, request);
                    false
                }
                None => matches!(request, WindowRequest::Close | WindowRequest::Quit),
            },
            WindowOp::Request(key, request) => {
                let Some(index) = self.child_for_key(key) else {
                    return false;
                };
                match request {
                    WindowRequest::Close => self.multi.children[index].multi.close_requested = true,
                    WindowRequest::Quit => {
                        if let Some(event_loop) = event_loop {
                            event_loop.exit();
                        }
                        return true;
                    }
                    other => {
                        if let Some(event_loop) = event_loop {
                            self.multi.children[index].apply_window_request(event_loop, other);
                        }
                    }
                }
                false
            }
            WindowOp::Title(key, title) => {
                let target = if key.is_primary() {
                    Some(self)
                } else {
                    self.child_for_key(key)
                        .map(|index| &mut self.multi.children[index])
                };
                if let Some(target) = target {
                    target.set_host_title(title);
                }
                false
            }
        }
    }

    fn set_host_title(&mut self, title: String) {
        if title == self.title {
            return;
        }
        if let Some(window) = &self.window {
            window.set_title(&title);
            window.request_redraw();
        }
        self.title = title;
        self.accessibility_full_update_pending = true;
    }

    /// Builds the window's app and opens the window, natively when there is an
    /// event loop and offscreen otherwise.
    fn spawn_child(
        &mut self,
        event_loop: Option<&ActiveEventLoop>,
        pending: PendingOpen,
        controller: &WindowsController,
    ) {
        let PendingOpen { key, spec, build } = pending;
        let mut app = build();
        app.share_windows(controller.clone());
        if let Some((width, height)) = spec.min_size {
            app.set_min_window_size(width, height);
        }
        if !spec.decorated {
            app.set_window_decorations(false);
        }
        let (width, height) = spec.size;
        app.resize(width, height);
        let scale = app.scale();
        let init_phys = PhysicalSize::new(
            (width * scale).round().max(1.0) as u32,
            (height * scale).round().max(1.0) as u32,
        );
        let glyph_atlas_id = app.atlas.id();
        let mut child = self.child_host(app, &spec, init_phys, glyph_atlas_id);
        child.multi.key = key;
        child.multi.fixed_size = !spec.resizable;
        child.multi.owner = spec.parent;
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            child.multi.parent = spec.parent.and_then(|parent| self.raw_handle_of(parent));
        }
        if let Some(wake) = self.multi.wake.clone() {
            let wake = WakeTarget::Child(Box::new(wake), key);
            child.app.redraw_signal.install_wake(wake.clone());
            child.multi.wake = Some(wake);
        }
        controller.note_wake(WindowKey::PRIMARY, self.app.redraw_signal());
        controller.note_wake(key, child.app.redraw_signal());
        if self.multi.listener.is_none() {
            let controller = controller.clone();
            self.multi.listener = Some(add_change_listener(move || controller.wake_all()));
        }
        match event_loop {
            Some(event_loop) => child.open_window(event_loop),
            None => {
                child.on_redraw_requested();
                child.sync_cursor();
            }
        }
        self.multi.children.push(child);
    }

    /// Makes the native window owned by its parent: an owned top-level window
    /// on Windows (not a child window, which would sit inside the parent's
    /// client area) and a child window on macOS. Elsewhere it does nothing.
    pub(super) fn with_owner(
        &self,
        attrs: winit::window::WindowAttributes,
    ) -> winit::window::WindowAttributes {
        #[cfg(target_os = "windows")]
        if let Some(winit::raw_window_handle::RawWindowHandle::Win32(handle)) = self.multi.parent {
            use winit::platform::windows::WindowAttributesExtWindows;
            return attrs.with_owner_window(handle.hwnd.get());
        }
        #[cfg(target_os = "macos")]
        if let Some(parent) = self.multi.parent {
            // SAFETY: the handle names a live window of this event loop. The
            // host closes a window's owned windows before or with it
            // (sweep_children), and closes the primary's owned windows before
            // hiding it to the tray (hide_window).
            return unsafe { attrs.with_parent_window(Some(parent)) };
        }
        attrs
    }

    /// Before the primary window hides to the tray, closes the secondary
    /// windows the system would destroy with it.
    pub(super) fn close_windows_owned_by_primary(&mut self) {
        if self.is_secondary() {
            return;
        }
        let mut any = false;
        for child in &mut self.multi.children {
            if child.multi.owner == Some(WindowKey::PRIMARY) && child.multi.parent.is_some() {
                child.multi.close_requested = true;
                any = true;
            }
        }
        if any {
            self.sweep_children();
        }
    }

    fn raw_handle_of(&self, key: WindowKey) -> Option<winit::raw_window_handle::RawWindowHandle> {
        use winit::raw_window_handle::HasWindowHandle;
        let window = if key.is_primary() {
            self.window.as_ref()
        } else {
            self.child_for_key(key)
                .and_then(|index| self.multi.children[index].window.as_ref())
        }?;
        window.window_handle().ok().map(|handle| handle.as_raw())
    }

    fn child_host(
        &self,
        app: App,
        spec: &WindowSpec,
        init_phys: PhysicalSize<u32>,
        glyph_atlas_id: u64,
    ) -> WindowedApp {
        WindowedApp {
            app,
            clipboard: if self.headless {
                HostClipboard::Memory(None)
            } else {
                HostClipboard::Native(SystemClipboard::new())
            },
            headless: self.headless,
            title: spec.title.clone(),
            decorated: spec.decorated,
            frame: Default::default(),
            window: None,
            renderer: None,
            started: true,
            accessibility: None,
            event_loop_proxy: self.event_loop_proxy.clone(),
            accessibility_full_update_pending: true,
            accessibility_published: Default::default(),
            cursor: PhysicalPosition::new(0.0, 0.0),
            cursor_inside: false,
            cursor_icon: UiCursorIcon::Default,
            cursor_synced_key: None,
            ime_area: None,
            glyph_atlas_id,
            interaction_trace: None,
            _debug_server: None,
            remount_trigger: "startup",
            remount_count: 0,
            subtree_replacement_count: 0,
            remount_counts_by_reason: BTreeMap::new(),
            last_remount: None,
            init_phys,
            deadline: None,
            interval_deadline: None,
            animation_deadline: None,
            modifiers: ModifiersState::default(),
            control_pressed: false,
            shift_pressed: false,
            raw_pointer_capture: Vec::new(),
            drag_text: None,
            last_text_click: None,
            drag_slider: None,
            backdrop_press: None,
            left_pointer_down: false,
            remount: None,
            multi: MultiWindow::default(),
        }
    }

    /// Drops the secondary windows that asked to close, then tells the app.
    pub(super) fn sweep_children(&mut self) {
        if !self.multi.children.iter().any(|c| c.multi.close_requested) {
            return;
        }
        // A closing window takes the windows it owns along, and theirs.
        loop {
            let closing: Vec<WindowKey> = self
                .multi
                .children
                .iter()
                .filter(|c| c.multi.close_requested)
                .map(|c| c.multi.key)
                .collect();
            let mut more = false;
            for child in &mut self.multi.children {
                if !child.multi.close_requested
                    && child
                        .multi
                        .owner
                        .is_some_and(|owner| closing.contains(&owner))
                {
                    child.multi.close_requested = true;
                    more = true;
                }
            }
            if !more {
                break;
            }
        }
        // Newest first: an owned window opened after its owner, and goes
        // before it so the system never destroys it with the owner.
        let mut closed = Vec::new();
        let mut index = self.multi.children.len();
        while index > 0 {
            index -= 1;
            if self.multi.children[index].multi.close_requested {
                let mut child = self.multi.children.remove(index);
                // The adapter and the renderer hold the window; drop them first.
                child.hide_window();
                closed.push(child.multi.key);
            }
        }
        closed.reverse();
        let controller = self.app.windows_controller();
        for key in closed {
            if let Some(controller) = &controller {
                controller.note_closed(key);
            }
            self.remount_trigger = "window_closed";
            self.app.dispatch_window_closed(key);
        }
        self.poll_remount();
        if self.multi.children.is_empty() {
            if let Some(listener) = self.multi.listener.take() {
                remove_change_listener(listener);
            }
        }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        if self.headless {
            self.on_redraw_requested();
        }
    }

    /// An event addressed to the secondary window `key`, on the native loop.
    pub(super) fn child_user_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        key: WindowKey,
        event: PlatformEvent,
    ) {
        if let Some(index) = self.child_for_key(key) {
            self.multi.children[index].user_event(event_loop, event);
            self.sweep_children();
        }
    }

    /// The debug command for `window` (the primary one when `None`).
    pub(super) fn route_debug_command(
        &mut self,
        event_loop: Option<&ActiveEventLoop>,
        window: Option<u64>,
        command: DebugCommand,
    ) -> DebugReply {
        let key = window.map_or(WindowKey::PRIMARY, WindowKey::from_id);
        if key.is_primary() {
            return self.handle_debug_command(event_loop, command);
        }
        let Some(index) = self.child_for_key(key) else {
            return DebugReply::error(404, format!("no window {}", key.id()));
        };
        let reply = self.multi.children[index].handle_debug_command(event_loop, command);
        self.sweep_children();
        reply
    }

    /// One window as the debug server lists it.
    fn debug_window(&self) -> Value {
        let size = self.app.size();
        json!({
            "key": self.multi.key.id(),
            "primary": !self.is_secondary(),
            "title": self.title,
            "size": { "width": size.width, "height": size.height },
        })
    }

    /// Every open window, the primary one first.
    pub(super) fn debug_windows(&self) -> Value {
        let mut windows = vec![self.debug_window()];
        windows.extend(self.multi.children.iter().map(|child| child.debug_window()));
        json!({ "windows": windows })
    }

    /// Handles one event of the offscreen loop that concerns a secondary
    /// window. Returns `true` when the app should end.
    pub(super) fn headless_child_event(&mut self, key: WindowKey, event: PlatformEvent) -> bool {
        let Some(index) = self.child_for_key(key) else {
            return false;
        };
        let child = &mut self.multi.children[index];
        match event {
            PlatformEvent::RedrawRequested => {
                let signal = child.app.redraw_signal();
                signal.drain_controller_wake(|| {
                    child.remount_trigger = "controller_wake";
                    child.poll_remount();
                });
                child.on_redraw_requested();
                child.sync_cursor();
            }
            PlatformEvent::Window(WindowRequest::Close) => child.multi.close_requested = true,
            PlatformEvent::Window(WindowRequest::Quit) => return true,
            _ => {}
        }
        self.sweep_children();
        false
    }
}
