use super::host::EscapeKey;
use super::window_renderer::WindowRenderer;
use super::*;

impl ApplicationHandler<PlatformEvent> for WindowedApp {
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // Tray and menu Quit, the debug server and autoclose all end here.
        self.report_final_geometry();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        // `resumed` can fire more than once; only create the window once.
        if self.window.is_some() || self.started {
            return;
        }
        self.started = true;
        // An app that lives in the tray starts without a window. The host
        // opens it on [`WindowRequest::Show`], or when the icon fails.
        if self.app.starts_hidden() {
            return;
        }
        self.open_window(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        // A secondary window's events belong to its own host state. The primary
        // window also takes events for ids it does not know, as it always has.
        match self.child_for_window(id) {
            Some(index) => {
                self.multi.children[index].handle_window_event(event_loop, event);
                self.sweep_children();
            }
            // A window that is gone (a closed secondary one) may still get its last events.
            None if self.window.as_ref().is_some_and(|w| w.id() != id) => {}
            None => self.handle_window_event(event_loop, event),
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: PlatformEvent) {
        match event {
            PlatformEvent::ForWindow(key, event) => self.child_user_event(event_loop, key, *event),
            PlatformEvent::RedrawWindow(key) => {
                self.child_user_event(event_loop, key, PlatformEvent::RedrawRequested)
            }
            PlatformEvent::AccessKit(event) => {
                if self.window.as_ref().map(|window| window.id()) != Some(event.window_id) {
                    if let Some(index) = self.child_for_window(event.window_id) {
                        let child = &mut self.multi.children[index];
                        child.user_event(event_loop, PlatformEvent::AccessKit(event));
                    }
                    return;
                }
                match event.window_event {
                    AccessKitWindowEvent::InitialTreeRequested => {
                        self.publish_full_accessibility_tree();
                    }
                    AccessKitWindowEvent::ActionRequested(request) => {
                        self.remount_trigger = "accesskit_action";
                        let text = match &request.data {
                            Some(schnellui::a11y::accesskit_reexport::ActionData::Value(v)) => {
                                Some(v.as_ref())
                            }
                            _ => None,
                        };
                        self.trace_a11y_action(
                            "accesskit",
                            request.action,
                            request.target_node,
                            text,
                        );
                        let acted = self.app.dispatch_action(&request);
                        if self.drain_pending_clipboard() | acted {
                            self.poll_remount();
                            if let Some(window) = &self.window {
                                window.request_redraw();
                            }
                        }
                    }
                    AccessKitWindowEvent::AccessibilityDeactivated => {}
                }
            }
            PlatformEvent::ReducedMotionChanged(reduce) => {
                self.remount_trigger = "reduced_motion";
                if self.app.apply_reduced_motion(reduce) {
                    // Completing a theme transition may have reconstructed the
                    // retained tree; syncing is harmless when only animation
                    // policy changed and essential in the reconstruction case.
                    self.sync_renderer_after_theme_rebuild();
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
            }
            PlatformEvent::GlobalShortcut(event) => {
                self.remount_trigger = "global_shortcut";
                if self.app.apply_global_shortcut_event(event) {
                    self.poll_remount();
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
            }
            PlatformEvent::GlobalMenu(event) => {
                self.remount_trigger = "global_menu";
                if self.apply_global_menu_event(event) {
                    self.poll_remount();
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
            }
            PlatformEvent::RedrawRequested => {
                // Do not wait for a compositor paint to settle controller work.
                // Winit can defer `WindowEvent::RedrawRequested` for an occluded
                // window, while terminal and other worker threads continue to
                // queue structural updates. Acknowledge before polling, so an
                // update racing this poll gets its own wake instead of being
                // coalesced behind a deferred paint.
                let redraw_signal = self.app.redraw_signal();
                redraw_signal.drain_controller_wake(|| {
                    self.remount_trigger = "controller_wake";
                    self.poll_remount();
                });
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            PlatformEvent::FocusRequested => {
                // A notification clicked while the window is in the tray.
                if self.window.is_none() {
                    self.show_window(event_loop);
                }
                if let Some(window) = &self.window {
                    window.set_minimized(false);
                    window.focus_window();
                    // Where the compositor does not hand over focus, at least flag the window.
                    if !window.has_focus() {
                        window.request_user_attention(Some(
                            winit::window::UserAttentionType::Informational,
                        ));
                    }
                }
            }
            PlatformEvent::Window(request) => self.apply_window_request(event_loop, request),
            PlatformEvent::Tray(event) => {
                self.remount_trigger = "tray";
                // Without its icon a hidden window could never come back.
                let failed = matches!(event, crate::platform::TrayEvent::Failed(_));
                if self.app.dispatch_tray_event(event) | failed {
                    self.poll_remount();
                }
                if failed && self.window.is_none() {
                    self.show_window(event_loop);
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            PlatformEvent::JumpList(event) => {
                self.remount_trigger = "jump_list";
                if self.app.dispatch_jump_list_event(event) {
                    self.poll_remount();
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            PlatformEvent::Instance(message) => {
                self.remount_trigger = "instance";
                if self.app.dispatch_instance_message(message) {
                    self.poll_remount();
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            #[cfg(any(
                test,
                feature = "fuzzing",
                all(debug_assertions, feature = "debug"),
                feature = "debug-instrumentation"
            ))]
            PlatformEvent::Debug(request) => {
                self.remount_trigger = "debug_instrumentation";
                let reply =
                    self.route_debug_command(Some(event_loop), request.window, request.command);
                let _ = request.reply.send(reply);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.autoclose_elapsed() {
            event_loop.exit();
            return;
        }
        self.sync_global_shortcuts();
        self.sync_global_menu();
        self.sync_tray();
        self.sync_jump_list();
        self.sync_windows(Some(event_loop));
        // Focus moved by any path this turn (keys, pointer, AccessKit, a
        // remount) decides whether the input method is on.
        self.sync_ime();
        self.report_geometry(Instant::now());
        self.flush_file_drops();
        let mut next_wake = self.idle_pass();
        for child in &mut self.multi.children {
            child.flush_file_drops();
            child.sync_ime();
            next_wake = [next_wake, child.idle_pass()].into_iter().flatten().min();
        }
        match next_wake {
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

impl WindowedApp {
    /// The per-window part of the idle pass: due scroll callbacks, animation
    /// and paced redraws. Returns when the window next needs the loop.
    fn idle_pass(&mut self) -> Option<Instant> {
        let now = Instant::now();
        // Trailing scroll callbacks own application state and may request a
        // structural replacement. They are taken out of the widget runtime
        // before they run; immediately poll the update hook so a settled scroll
        // can replace virtualized content without waiting for another input.
        if schnellui::widgets::fire_due_scroll_callbacks(&self.app.widgets, now) {
            self.poll_remount();
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
        // A finger that rests is a long press with no further event.
        if self.run_touch_timers() {
            self.poll_remount();
        }
        // Async SVG rasterizations in flight (SOUL §8.1): keep redrawing —
        // each frame drains what finished, vsync paces the loop, and the
        // requests stop the moment the count hits zero. Windowed mode never
        // blocks on images; they pop in a frame or two after a (re)mount.
        let animation_active = self.app.wants_animation_frame();
        let (animation_due, animation_wake) =
            pace_animation_redraw(animation_active, now, &mut self.animation_deadline);
        if animation_due {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        let interval_wake = if let Some(interval) = self.app.redraw_interval {
            let deadline = self.interval_deadline.get_or_insert_with(|| now + interval);
            if now >= *deadline {
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
                *deadline = now + interval;
            }
            Some(*deadline)
        } else {
            self.interval_deadline = None;
            None
        };
        let scroll_wake = schnellui::widgets::next_scroll_callback_deadline(&self.app.widgets);
        let geometry_wake = self.multi.geometry.deadline();
        [
            self.touch_deadline(),
            self.deadline,
            interval_wake,
            animation_wake,
            scroll_wake,
            geometry_wake,
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

impl WindowedApp {
    /// Handles one event of this window, whether it is the primary or a secondary one.
    fn handle_window_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        self.remount_trigger = window_event_name(&event);
        // Only pointer-related events, or a scene whose structure or geometry moved
        // under the pointer, can change the semantic cursor.
        let pointer_event = matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::CursorLeft { .. }
                | WindowEvent::CursorEntered { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::Touch(_)
                | WindowEvent::Focused(_)
        );
        if matches!(
            event,
            WindowEvent::KeyboardInput { .. }
                | WindowEvent::Ime(_)
                | WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::Touch(_)
        ) {
            self.app.note_input();
        }
        // AccessKit needs focus, move, and resize notifications before the app
        // handles them. This ordering is part of the adapter contract.
        if let (Some(accessibility), Some(window)) =
            (self.accessibility.as_mut(), self.window.as_ref())
        {
            accessibility.process_event(window.as_ref(), &event);
        }
        let tail = match event {
            WindowEvent::CloseRequested => self.on_close_requested(event_loop),
            // The system destroyed a secondary window, as Windows does with
            // an owner's windows. Drop it and tell the app.
            WindowEvent::Destroyed if self.is_secondary() => {
                self.multi.close_requested = true;
                EventTail::Skip
            }
            WindowEvent::ModifiersChanged(m) => self.on_modifiers_changed(m),
            WindowEvent::Focused(false) => self.on_focus_lost(),
            WindowEvent::Focused(true) => self.on_focus_gained(),
            WindowEvent::ThemeChanged(native) => self.on_theme_changed(native),
            WindowEvent::KeyboardInput { event, .. } => self.on_keyboard_input(event_loop, event),
            WindowEvent::Ime(ime) => self.on_ime(ime),
            WindowEvent::CursorMoved { position, .. } => self.on_cursor_moved(position),
            WindowEvent::CursorLeft { .. } => self.on_cursor_left(),
            WindowEvent::MouseInput { state, button, .. } => self.on_mouse_input(state, button),
            WindowEvent::MouseWheel { delta, .. } => self.on_mouse_wheel(delta),
            WindowEvent::Touch(touch) => self.on_touch(
                touch.phase,
                (Some(touch.device_id), touch.id),
                touch.location,
            ),
            WindowEvent::Resized(size) => self.on_resized(size),
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                mut inner_size_writer,
            } => {
                if let Some(size) = self.on_scale_factor_changed(scale_factor) {
                    let _ = inner_size_writer.request_inner_size(size);
                }
                EventTail::Normal
            }
            WindowEvent::Moved(position) => self.on_moved(position),
            WindowEvent::HoveredFile(path) => self.on_hovered_file(path),
            WindowEvent::DroppedFile(path) => self.on_dropped_file(path),
            WindowEvent::HoveredFileCancelled => self.on_hover_cancelled(),
            WindowEvent::RedrawRequested => self.on_redraw_requested(),
            _ => EventTail::Normal,
        };
        if tail == EventTail::Skip {
            return;
        }
        // An input handler above may have asked the host for a different screen
        // (e.g. a switcher tab's on:select) — swap the new tree in under the live
        // window before going back to sleep (SOUL §8).
        if tail == EventTail::Normal {
            self.poll_remount();
        }
        // Scroll offsets and paint marks move content under a still pointer, and
        // registered cursor providers may depend on arbitrary state.
        if pointer_event
            || !self.app.cursor_bindings.is_empty()
            || self.cursor_synced_key != Some(self.cursor_sync_state())
        {
            self.sync_cursor();
        }
        if self.autoclose_elapsed() {
            event_loop.exit();
        }
    }
}

/// What `window_event` does after a family handler returns.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EventTail {
    /// Run the common epilogue (remount poll, cursor sync, autoclose).
    Normal,
    /// The handler finished the event; skip the epilogue.
    Skip,
    /// A structural update must wait for the next redraw, so do not poll it now.
    UpdateDeferred,
    /// The handler already polled the structural update this event.
    UpdatePolled,
}

/// One method per window-event family, called from the short match in
/// `ApplicationHandler::window_event`.
impl WindowedApp {
    /// Starts, replaces or ends the platform's global shortcut session when
    /// the app's registered set changed. A comparison of two integers when it
    /// did not. Hosts without an event loop proxy (headless) never ask the
    /// system for anything.
    pub(super) fn sync_global_shortcuts(&mut self) {
        if !self.app.global_shortcuts_stale() {
            return;
        }
        let Some(proxy) = self.event_loop_proxy.clone() else {
            return;
        };
        self.app.sync_global_shortcut_session(|set| {
            crate::platform::GlobalShortcuts::register(set, move |event| {
                let _ = proxy.send_event(PlatformEvent::GlobalShortcut(event));
            })
        });
    }

    /// Shows, replaces or takes down the system menu bar when the app's menu
    /// changed. A comparison of two integers when it did not. Hosts without an
    /// event loop proxy (headless) never touch the platform, and where the
    /// system has no global menu the model is simply kept.
    pub(super) fn sync_global_menu(&mut self) {
        if !self.app.global_menu_stale() {
            return;
        }
        let Some(proxy) = self.event_loop_proxy.clone() else {
            return;
        };
        self.app.sync_global_menu_session(|menu| {
            crate::platform::GlobalMenu::show(menu, move |event| {
                let _ = proxy.send_event(PlatformEvent::GlobalMenu(event));
            })
        });
    }

    /// Shows, updates or takes down the tray icon when the app's model
    /// changed. A comparison of two integers when it did not. Hosts without an
    /// event loop proxy (headless) never touch the platform.
    pub(super) fn sync_tray(&mut self) {
        if !self.app.tray_stale() {
            return;
        }
        let Some(proxy) = self.event_loop_proxy.clone() else {
            return;
        };
        self.app.sync_tray_session(|icon| {
            crate::platform::Tray::show(icon, move |event| {
                let _ = proxy.send_event(PlatformEvent::Tray(event));
            })
        });
    }

    /// Hands a changed jump list to the system. A comparison of two integers
    /// when it did not change.
    pub(super) fn sync_jump_list(&mut self) {
        if !self.app.jump_list_stale() {
            return;
        }
        let Some(proxy) = self.event_loop_proxy.clone() else {
            return;
        };
        self.app.sync_jump_list_session(|list| {
            crate::platform::JumpListSession::show(list, move |event| {
                let _ = proxy.send_event(PlatformEvent::JumpList(event));
            })
        });
    }

    /// Creates the native window, its renderer and its accessibility
    /// adapter, and shows it. Used at start and when a window hidden to the
    /// tray comes back.
    pub(super) fn open_window(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        self.decorated = self.app.window_decorated();
        let monitors: Vec<crate::platform::MonitorInfo> = event_loop
            .available_monitors()
            .map(|m| crate::platform::MonitorInfo {
                name: m.name(),
                position: (m.position().x, m.position().y),
                size: (m.size().width, m.size().height),
                scale_factor: m.scale_factor(),
            })
            .collect();
        #[cfg(target_os = "linux")]
        let can_position =
            !winit::platform::wayland::ActiveEventLoopExtWayland::is_wayland(event_loop);
        #[cfg(not(target_os = "linux"))]
        let can_position = true;
        let restored = self.begin_geometry(&monitors, can_position);
        let attrs = Window::default_attributes()
            .with_title(self.title.clone())
            .with_decorations(self.decorated)
            // AccessKit must attach before the native window is shown. Creating
            // it visible first silently prevents reliable platform registration.
            .with_visible(false)
            .with_resizable(!self.multi.fixed_size)
            .with_inner_size(self.init_phys);
        let attrs = match &restored {
            Some(plan) => {
                let attrs = match plan.position {
                    Some((x, y)) => attrs.with_position(winit::dpi::PhysicalPosition::new(x, y)),
                    None => attrs,
                };
                // Maximized and fullscreen wait until the window is about to
                // show: on Windows, maximizing at creation shows the window
                // (ShowWindow SW_MAXIMIZE) before AccessKit attaches, and the
                // adapter panics on a visible window.
                attrs
            }
            None => attrs,
        };
        // An owned window stays above its parent where the system supports it.
        let attrs = self.with_owner(attrs);
        let attrs = match self.app.min_window_size() {
            Some((width, height)) => {
                attrs.with_min_inner_size(winit::dpi::LogicalSize::new(width, height))
            }
            None => attrs,
        };
        // The Wayland app id and X11 class, so the desktop matches the window to the
        // app's .desktop file and portal permissions.
        #[cfg(target_os = "linux")]
        let attrs = match crate::platform::app_id() {
            Some(id) => {
                winit::platform::wayland::WindowAttributesExtWayland::with_name(attrs, id, id)
            }
            None => attrs,
        };
        // The launcher's startup notification token (XDG_ACTIVATION_TOKEN on
        // Wayland, DESKTOP_STARTUP_ID on X11). With it the compositor focuses
        // the new window and ends the launch feedback. The variables stay in
        // the environment: removing them races with other threads reading it,
        // so apps that start programs leave them out of those programs' env.
        #[cfg(target_os = "linux")]
        let attrs = {
            use winit::platform::startup_notify::{
                EventLoopExtStartupNotify, WindowAttributesExtStartupNotify,
            };
            match event_loop.read_token_from_env() {
                Some(token) => attrs.with_activation_token(token),
                None => attrs,
            }
        };
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("windowed: could not create window: {e}");
                self.exit_or_close(event_loop);
                return;
            }
        };
        self.window_scale = window.scale_factor();
        if let Some(native) = window.theme() {
            let scheme = match native {
                WinitTheme::Light => crate::ColorScheme::Light,
                WinitTheme::Dark => crate::ColorScheme::Dark,
            };
            let _ = self.app.apply_color_scheme(scheme);
        }
        let size = window.inner_size();
        let (pw, ph) = (size.width.max(1), size.height.max(1));
        let proxy = self
            .event_loop_proxy
            .clone()
            .expect("native event loop proxy");
        // The GPU starts on a worker thread behind the CPU renderer; its wake
        // redraws, which switches the window over.
        let key = self.multi.key;
        let wake = move || {
            let event = if key.is_primary() {
                PlatformEvent::RedrawRequested
            } else {
                PlatformEvent::RedrawWindow(key)
            };
            let _ = proxy.send_event(event);
        };
        match WindowRenderer::new(window.clone(), pw, ph, self.app.backend(), wake) {
            Ok(mut r) => {
                r.set_scale(self.app.scale());
                r.set_clear_color(self.app.clear_color());
                self.renderer = Some(r);
            }
            Err(e) => {
                eprintln!("windowed: renderer init failed: {e}");
                self.exit_or_close(event_loop);
                return;
            }
        }
        // Relayout at the surface's logical size (physical ÷ scale).
        let scale = self.app.scale();
        self.app.resize(pw as f32 / scale, ph as f32 / scale);
        // Establish valid semantic bounds before AT-SPI can request the initial
        // tree. Later redraws preserve dirty state until the adapter consumes it.
        self.app.frame();
        let accessibility = AccessKitAdapter::with_event_loop_proxy(
            event_loop,
            window.as_ref(),
            self.event_loop_proxy
                .clone()
                .expect("native event loop proxy"),
        );
        #[cfg(windows)]
        {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) {
                self.app.note_native_window(h.hwnd.get());
            }
        }
        // After AccessKit attached: see the note where the attributes are built.
        if let Some(plan) = &restored {
            if plan.maximized {
                window.set_maximized(true);
            }
            if plan.fullscreen {
                window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
            }
        }
        window.set_visible(true);
        self.accessibility = Some(accessibility);
        self.window = Some(window);
        self.note_window_maximized();
        if self.multi.geometry.current().is_none() {
            let seen = self.observed_geometry(size, None);
            self.multi.geometry.seed(seen.into());
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// Destroys the window, keeping the app and the event loop running, so
    /// the app lives on in the tray. The window comes back at its last size.
    pub(super) fn hide_window(&mut self) {
        if self.window.is_none() {
            return;
        }
        self.close_windows_owned_by_primary();
        let Some(window) = self.window.take() else {
            return;
        };
        let size = window.inner_size();
        if size.width > 0 && size.height > 0 {
            self.init_phys = size;
        }
        // The window closes: report where it was, and open at that place again.
        if !self.is_secondary() {
            if let Some(geometry) = self.multi.geometry.finish() {
                self.multi.geometry.pending = Some(geometry.clone());
                self.app
                    .dispatch_window_geometry_changed(crate::WindowKey::PRIMARY, geometry);
            }
        }
        // The adapter and the renderer hold the window; drop them first.
        self.accessibility = None;
        self.renderer = None;
        drop(window);
        self.cursor_inside = false;
        self.drag_text = None;
        self.drag_slider = None;
        self.backdrop_press = None;
        self.left_pointer_down = false;
        self.raw_pointer_capture.clear();
        self.touch = Default::default();
        self.ime_area = None;
        self.ime_purpose = crate::ImePurpose::Normal;
        self.cursor_synced_key = None;
        self.accessibility_full_update_pending = true;
    }

    /// Opens a hidden window, or raises an open one.
    pub(super) fn show_window(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            self.open_window(event_loop);
            self.poll_remount();
        }
        if let Some(window) = &self.window {
            window.set_minimized(false);
            window.focus_window();
            window.request_redraw();
        }
    }

    fn on_close_requested(&mut self, event_loop: &ActiveEventLoop) -> EventTail {
        if !self.is_secondary() && self.app.closes_to_tray() {
            self.hide_window();
            return EventTail::Skip;
        }
        self.exit_or_close(event_loop);
        EventTail::Skip
    }

    fn on_modifiers_changed(&mut self, m: winit::event::Modifiers) -> EventTail {
        self.modifiers = m.state();
        EventTail::Normal
    }

    pub(super) fn on_focus_lost(&mut self) -> EventTail {
        self.reset_touch();
        let before = self.interaction_snapshot(self.cursor_logical());
        let widget_state = schnellui::widgets::interaction_debug_state(&self.app.widgets);
        if !self.raw_pointer_capture.is_empty()
            || self.drag_text.is_some()
            || self.drag_slider.is_some()
            || widget_state.content_drag_source.is_some()
            || widget_state.dialog_pointer_capture
        {
            self.trace_with(
                "interaction_interrupted_by_window_blur",
                |_| json!({ "severity": "warning", "before": before.clone() }),
            );
        }
        let result = self
            .app
            .dispatch_focused_input(FocusedInputEvent::Focus(RawFocusEvent::WindowLost));
        if self.apply_focused_input_result(result) {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        self.modifiers = ModifiersState::default();
        self.control_pressed = false;
        self.shift_pressed = false;
        self.raw_pointer_capture.clear();
        self.left_pointer_down = false;
        let _ = self.app.end_scrollbar_pointer();
        let _ = self.app.update_edge_auto_scroll(
            Point {
                x: f32::NEG_INFINITY,
                y: f32::NEG_INFINITY,
            },
            false,
        );
        self.trace_with(
            "window_focus",
            |_| json!({ "focused": false, "before": before }),
        );
        EventTail::Normal
    }

    pub(super) fn on_focus_gained(&mut self) -> EventTail {
        let result = self
            .app
            .dispatch_focused_input(FocusedInputEvent::Focus(RawFocusEvent::WindowGained));
        if self.apply_focused_input_result(result) {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        let snapshot = self.interaction_snapshot(self.cursor_logical());
        self.trace_with(
            "window_focus",
            |_| json!({ "focused": true, "interaction": snapshot }),
        );
        EventTail::Normal
    }

    pub(super) fn on_theme_changed(&mut self, native: WinitTheme) -> EventTail {
        let scheme = match native {
            WinitTheme::Light => crate::ColorScheme::Light,
            WinitTheme::Dark => crate::ColorScheme::Dark,
        };
        if self.app.apply_color_scheme(scheme) {
            self.sync_renderer_after_theme_rebuild();
        }
        EventTail::Normal
    }

    fn on_keyboard_input(&mut self, event_loop: &ActiveEventLoop, event: KeyEvent) -> EventTail {
        // Traced before any handler can consume it, with the same record a
        // debug key produces. Skipped without a recorder: no format, no JSON.
        if self.active_trace().is_some() {
            let ctrl = self.modifiers.control_key() || self.control_pressed;
            self.trace_key_input(
                "window",
                || format!("{:?}", event.logical_key),
                KeyTrace {
                    state: if event.state == ElementState::Pressed {
                        "pressed"
                    } else {
                        "released"
                    },
                    repeat: event.repeat,
                    shift: self.shift_held(),
                    ctrl,
                    alt: self.modifiers.alt_key(),
                    super_key: self.modifiers.super_key(),
                    text: event.text.as_deref(),
                },
            );
        }
        if is_control_key(&event.logical_key, event.physical_key) {
            self.control_pressed = event.state == ElementState::Pressed;
        }
        if is_shift_key(&event.logical_key, event.physical_key) {
            self.shift_pressed = event.state == ElementState::Pressed;
        }
        // A key press makes the keyboard the way focus moves from here, so
        // a control a shortcut focuses wears the ring, even when the key
        // went to a raw surface such as a terminal.
        if event.state == ElementState::Pressed {
            self.app.keyboard_modality = true;
            let _ = self.app.stop_touch_scroll();
        }
        // Any key that does something (a highlight move, Enter, Space, a
        // typed character, a shortcut) takes hover from the resting pointer,
        // so a key the pointer happens to rest on does not look pressed.
        if event.state == ElementState::Pressed
            && !matches!(
                event.logical_key,
                Key::Named(
                    NamedKey::Shift
                        | NamedKey::Control
                        | NamedKey::Alt
                        | NamedKey::AltGraph
                        | NamedKey::Super
                        | NamedKey::Meta
                        | NamedKey::Hyper
                        | NamedKey::CapsLock
                        | NamedKey::NumLock
                        | NamedKey::ScrollLock
                        | NamedKey::Fn
                        | NamedKey::FnLock
                        | NamedKey::Symbol
                        | NamedKey::SymbolLock
                )
            )
            && self.app.hold_pointer_hover()
        {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        // Full-fidelity raw surfaces see modifiers, releases, repeats,
        // F/keypad identities and layout text before any browser-like
        // SchnellUI shortcut or editing behavior can consume them.
        // An open menu takes the keys before a raw surface does, so Escape
        // and the arrows reach the menu a terminal's pane opened.
        if !self.app.context_menu_is_open()
            && (self.dispatch_raw_clipboard_chord(&event) || self.dispatch_raw_key(&event))
        {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            return EventTail::Skip;
        }
        if event.state == ElementState::Pressed {
            let navigation = match event.logical_key {
                Key::Named(NamedKey::BrowserBack) => Some(crate::Navigation::Back),
                Key::Named(NamedKey::BrowserForward) => Some(crate::Navigation::Forward),
                _ => None,
            };
            if let Some(navigation) = navigation {
                if self.app.dispatch_navigation(navigation) {
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
                return EventTail::Normal;
            }
            // Escape closes an open menu, then an open list, then the
            // top-most dialog. A persistent dialog still consumes it. Without an overlay it
            // exits the window only when the app asked for that
            // (`App::set_escape_exits`); otherwise it goes on to the
            // focused widget like any other key.
            if matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
                match self.dispatch_escape_key() {
                    EscapeKey::Handled(changed) => {
                        if changed {
                            if let Some(w) = &self.window {
                                w.request_redraw();
                            }
                        }
                        // Dismiss handlers commonly request a
                        // structural remount; perform it before the
                        // early return from this Escape event.
                        self.poll_remount();
                        self.sync_cursor();
                        return EventTail::Skip;
                    }
                    EscapeKey::Exit => {
                        self.exit_or_close(event_loop);
                        return EventTail::Skip;
                    }
                    EscapeKey::Pass => {}
                }
            }
            let context_key = matches!(&event.logical_key, Key::Named(NamedKey::ContextMenu))
                || (self.shift_held() && matches!(&event.logical_key, Key::Named(NamedKey::F10)));
            if context_key {
                let opener = self.app.focused_widget();
                let mut changed = self.app.dismiss_context_menu();
                if self.open_focused_context_menu() {
                    changed = true;
                    if let Some(opener) = opener {
                        let _ = self.app.menu_opened_from_keyboard(opener);
                    }
                }
                if changed {
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
                return EventTail::Skip;
            }
            if self.app.context_menu_is_open() {
                if self.context_menu_key(&event) {
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
                return EventTail::Skip;
            }
            // Tab focus traversal + text editing on the focused input
            // (SOUL §6.3 keyboard path — the same dispatches an inbound
            // AccessKit Focus/SetValue action reaches).
            if self.handle_key(&event) {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
        }
        EventTail::Normal
    }

    pub(super) fn on_ime(&mut self, ime: winit::event::Ime) -> EventTail {
        // An on-screen keyboard types this way.
        if matches!(ime, winit::event::Ime::Commit(_)) {
            let _ = self.app.stop_touch_scroll();
        }
        let ime = match ime {
            winit::event::Ime::Enabled => RawImeEvent::Enabled,
            winit::event::Ime::Disabled => RawImeEvent::Disabled,
            winit::event::Ime::Preedit(text, cursor) => RawImeEvent::Preedit { text, cursor },
            winit::event::Ime::Commit(text) => RawImeEvent::Commit(text),
        };
        if let RawImeEvent::Commit(text) = &ime {
            self.trace_key_input(
                "window",
                || "ime_commit".to_owned(),
                KeyTrace {
                    state: "pressed",
                    repeat: false,
                    shift: false,
                    ctrl: false,
                    alt: false,
                    super_key: false,
                    text: Some(text),
                },
            );
        }
        let result = self.app.dispatch_ime(ime);
        if self.apply_focused_input_result(result) {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        EventTail::Normal
    }

    /// winit sends one event per file. They wait for the next idle pass,
    /// where [`WindowedApp::flush_file_drops`] reports them together.
    pub(super) fn on_hovered_file(&mut self, path: std::path::PathBuf) -> EventTail {
        self.file_drops.hovered.push(path);
        EventTail::Skip
    }

    pub(super) fn on_dropped_file(&mut self, path: std::path::PathBuf) -> EventTail {
        self.file_drops.dropped.push(path);
        EventTail::Skip
    }

    pub(super) fn on_hover_cancelled(&mut self) -> EventTail {
        self.file_drops.hovered.clear();
        self.file_drops.cancelled = true;
        EventTail::Skip
    }

    pub(super) fn on_cursor_moved(&mut self, position: PhysicalPosition<f64>) -> EventTail {
        if self.touch_takes_mouse_move(Some(position)) {
            return EventTail::Skip;
        }
        self.pointer_moved(position)
    }

    /// The pointer moved, by the mouse or by a finger that drags.
    pub(super) fn pointer_moved(&mut self, position: PhysicalPosition<f64>) -> EventTail {
        self.cursor = position;
        self.cursor_inside = true;
        let p = self.cursor_logical();
        self.app.settle_reveal_before_pointer();
        if self
            .active_trace()
            .is_some_and(InteractionRecorder::includes_pointer_moves)
        {
            let snapshot = self.interaction_snapshot(p);
            self.trace("pointer_move", snapshot);
        }
        if self.app.update_pointer_proximity(p) {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        let captured = !self.raw_pointer_capture.is_empty();
        let modifiers = self.held_modifiers();
        let result = if captured {
            self.app
                .dispatch_focused_pointer(p, modifiers, RawPointerAction::Move, true)
        } else if self.app.content_drag_pending() {
            // A tab or pane dragged over a terminal that reports the mouse
            // goes on to its drop target: the surface under it only hears
            // that the pointer left.
            self.app.leave_hover_surface_unless(None, p, modifiers)
        } else {
            self.app.dispatch_hover_pointer(p, modifiers)
        };
        if self.apply_focused_input_result(result) || captured {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            return EventTail::Skip;
        }
        if self.app.scrollbar_pointer_active() {
            let _ = self.app.update_scrollbar_pointer(p);
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            return EventTail::Skip;
        }
        if self.app.update_edge_auto_scroll(p, self.left_pointer_down) {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        if self.app.update_dialog_pointer(p) {
            self.sync_cursor();
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            return EventTail::Skip;
        }
        if self.app.update_drag(p) {
            self.sync_cursor();
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        // A live left-button drag on a text input extends its selection
        // (SOUL §6.3 pointer-selection path).
        if let Some(id) = self.drag_text {
            if self
                .app
                .dispatch_text_pointer_action(id, p, TextPointerAction::Drag)
            {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
        }
        if let Some(id) = self.drag_slider {
            if self.app.dispatch_slider_pointer(id, p) {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
        }
        EventTail::Normal
    }

    pub(super) fn on_cursor_left(&mut self) -> EventTail {
        if self.touch_takes_mouse_move(None) {
            return EventTail::Skip;
        }
        self.pointer_left()
    }

    /// The pointer left the window, or the finger that stood in for it lifted.
    pub(super) fn pointer_left(&mut self) -> EventTail {
        self.cursor_inside = false;
        let snapshot = self.interaction_snapshot(self.cursor_logical());
        self.trace("pointer_left", snapshot);
        let _ = self.app.update_edge_auto_scroll(
            Point {
                x: f32::NEG_INFINITY,
                y: f32::NEG_INFINITY,
            },
            false,
        );
        if self.app.update_pointer_proximity(Point {
            x: f32::NEG_INFINITY,
            y: f32::NEG_INFINITY,
        }) {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        let modifiers = self.held_modifiers();
        let left = self.app.leave_hover_surface_unless(
            None,
            Point {
                x: f32::NEG_INFINITY,
                y: f32::NEG_INFINITY,
            },
            modifiers,
        );
        if self.apply_focused_input_result(left) {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        // The stored icon follows: outside the window nothing is hovered. The
        // OS restores the real cursor itself.
        self.sync_cursor();
        EventTail::Normal
    }

    pub(super) fn on_mouse_input(&mut self, state: ElementState, button: MouseButton) -> EventTail {
        if state == ElementState::Pressed {
            self.yield_touch_to_mouse();
        }
        self.pointer_button(state, button)
    }

    /// A button went down or up, on the mouse or by a finger.
    pub(super) fn pointer_button(&mut self, state: ElementState, button: MouseButton) -> EventTail {
        // Several events can land between two redraws. A press or release
        // must find widgets where the earlier ones put them (a dragged dialog
        // grabbed again), not where the last frame drew them.
        if self.app.layout_pending() {
            let _ = self.app.settle_frame();
        }
        self.app.settle_reveal_before_pointer();
        // A button let go after the pointer left the window happens nowhere:
        // it must not hover or reveal a tooltip at the last inside position.
        let p = self.resting_pointer();
        // Without the system frame, the window's edges and the app's title
        // bar move and resize it; the window system owns the press from here.
        if button == MouseButton::Left
            && state == ElementState::Pressed
            && self.raw_pointer_capture.is_empty()
            && self.begin_frame_drag(p)
        {
            return EventTail::Skip;
        }
        let scrollbar_released = if button == MouseButton::Left {
            self.left_pointer_down = state == ElementState::Pressed;
            if state == ElementState::Released {
                let _ = self.app.update_edge_auto_scroll(p, false);
                self.app.end_scrollbar_pointer()
            } else {
                false
            }
        } else {
            false
        };
        let raw_button = raw_pointer_button(button);
        let captured = self.raw_pointer_capture.contains(&raw_button);
        let snapshot = self.interaction_snapshot(p);
        self.trace_with("pointer_button", |_| {
            json!({
                "state": debug_label(state),
                "button": debug_label(button),
                "was_raw_captured": captured,
                "interaction": snapshot,
            })
        });
        if state == ElementState::Pressed {
            let hit = schnellui::widgets::hit_test(&self.app.widgets.clone(), self.app.scene(), p);
            if let Some(target) = hit.and_then(|id| self.app.focused_input_target_from(id)) {
                let focus_changed = self.app.pointer_focus(Some(target));
                let result = self.app.dispatch_focused_pointer(
                    p,
                    self.held_modifiers(),
                    RawPointerAction::Button {
                        button: raw_button,
                        state: RawInputState::Pressed,
                    },
                    false,
                );
                if self.apply_focused_input_result(result) {
                    if !self.raw_pointer_capture.contains(&raw_button) {
                        self.raw_pointer_capture.push(raw_button);
                    }
                    let interaction = self.interaction_snapshot(p);
                    self.trace_with("pointer_button_result", |_| {
                        json!({
                            "route": "focused_raw_surface",
                            "state": "pressed",
                            "handled": true,
                            "interaction": interaction,
                        })
                    });
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                    return EventTail::Skip;
                }
                if focus_changed {
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
            }
        } else {
            let result = self.app.dispatch_focused_pointer(
                p,
                self.held_modifiers(),
                RawPointerAction::Button {
                    button: raw_button,
                    state: RawInputState::Released,
                },
                captured,
            );
            self.raw_pointer_capture
                .retain(|pressed| *pressed != raw_button);
            if self.apply_focused_input_result(result) || captured {
                let interaction = self.interaction_snapshot(p);
                self.trace_with("pointer_button_result", |_| {
                    json!({
                        "route": "focused_raw_surface",
                        "state": "released",
                        "handled": true,
                        "interaction": interaction,
                    })
                });
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
                return EventTail::Skip;
            }
        }
        // Back and forward step the application's history where no raw
        // surface took them. The epilogue applies the remount it asks for.
        if let Some(navigation) = pointer_navigation(button) {
            if state == ElementState::Pressed && self.app.dispatch_navigation(navigation) {
                self.trace_with(
                    "pointer_button_result",
                    |_| json!({ "route": "navigation", "handled": true }),
                );
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            return EventTail::Normal;
        }
        if scrollbar_released {
            let _ = self.app.set_active_interaction(None);
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            return EventTail::Skip;
        }
        if button == MouseButton::Right && state == ElementState::Pressed {
            let mut redraw = self.app.dismiss_context_menu();
            let hit = schnellui::widgets::hit_test(&self.app.widgets.clone(), self.app.scene(), p);
            let source = hit.and_then(|id| {
                schnellui::widgets::context_menu_source(
                    &self.app.widgets.clone(),
                    self.app.scene(),
                    id,
                )
            });
            if let Some(id) = source {
                // Only a text field takes focus from a secondary press: its
                // Cut, Copy and Paste act on it. Any other source, such as a
                // tab or a drag handle, leaves focus where it was, so the
                // menu closing gives the keys back to that control.
                let editable = self.app.scene().node(id).is_some_and(|node| {
                    matches!(
                        node.kind,
                        schnellui::scene::WidgetKind::TextInput
                            | schnellui::scene::WidgetKind::TextArea
                    )
                });
                if editable {
                    redraw |= self.app.pointer_focus(Some(id));
                }
                let can_paste = self.clipboard.read_text().is_ok();
                redraw |= self.app.open_context_menu(id, p, can_paste);
            }
            self.drag_text = None;
            self.drag_slider = None;
            self.last_text_click = None;
            if redraw {
                self.app.update_pointer_proximity(p);
                self.sync_cursor();
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            return EventTail::Skip;
        }
        if button == MouseButton::Left {
            if state == ElementState::Pressed {
                if self.app.begin_scrollbar_pointer(p) {
                    let _ = self.app.update_edge_auto_scroll(p, false);
                    let _ = self.app.set_active_interaction(None);
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                    return EventTail::Skip;
                }
                let _ = self.app.update_edge_auto_scroll(p, true);
                // physical → logical: hit-testing + layout are in logical px.
                let hit =
                    schnellui::widgets::hit_test(&self.app.widgets.clone(), self.app.scene(), p);
                if self.app.context_menu_is_open() {
                    let slider = hit.and_then(|id| {
                        let changed = self.app.press_context_menu_slider(id, p)?;
                        Some((id, changed))
                    });
                    let changed = match hit {
                        // A slider row is held and dragged; the menu stays open.
                        Some(_) if slider.is_some() => {
                            let (id, changed) = slider.expect("checked above");
                            self.drag_slider = Some(id);
                            self.drag_text = None;
                            changed
                        }
                        Some(id)
                            if schnellui::widgets::context_menu_item(
                                &self.app.widgets,
                                self.app.scene(),
                                id,
                            ) =>
                        {
                            self.activate_context_menu_item(id)
                        }
                        _ => self.app.dismiss_context_menu(),
                    };
                    if changed {
                        self.app.update_pointer_proximity(p);
                        self.sync_cursor();
                        if let Some(w) = &self.window {
                            w.request_redraw();
                        }
                    }
                    return EventTail::Skip;
                }
                // Pressing a window, on its title or anywhere else, activates it.
                let activated = self.app.activate_window_at(hit);
                if self.app.begin_dialog_pointer(p) {
                    let dismissed = schnellui::widgets::dismiss_open_dropdowns(
                        &self.app.widgets.clone(),
                        self.app.scene_mut(),
                        hit,
                    );
                    self.drag_text = None;
                    self.drag_slider = None;
                    self.last_text_click = None;
                    if dismissed {
                        self.poll_remount();
                    }
                    self.sync_cursor();
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                    return EventTail::Skip;
                }
                // The pointer path converges with the AccessKit action path
                // on one handler (SOUL §6.3): hit_test → focus + click. A
                // press on a text input focuses it and places the caret
                // (Shift extends the selection); a press anywhere else
                // blurs and dispatches the click.
                let mut redraw = self.app.set_active_interaction(hit);
                let hit_input = hit.filter(|&id| {
                    matches!(self.app.scene().node(id),
                        Some(n) if n.kind == WidgetKind::TextInput
                            || n.kind == WidgetKind::TextArea)
                });
                let hit_slider = hit.filter(|&id| {
                    self.app.scene().node(id).map(|n| n.kind) == Some(WidgetKind::Slider)
                });
                if let Some(id) = hit_input {
                    redraw |= self.app.pointer_focus(Some(id));
                    let action = self.text_press_action(id, p);
                    redraw |= self.app.dispatch_text_pointer_action(id, p, action);
                    let collapsed_combo = self.app.scene().a11y(id).is_some_and(|a| {
                        schnellui::a11y::Role::from_u16(a.role) == schnellui::a11y::Role::ComboBox
                            && !schnellui::a11y::StateFlags(a.state)
                                .contains(schnellui::a11y::StateFlags::EXPANDED)
                    });
                    // A long press selects a word; only a tap opens the list.
                    if collapsed_combo && !self.touch.selects_word() {
                        redraw |= schnellui::widgets::dispatch_click(
                            &self.app.widgets.clone(),
                            self.app.scene_mut(),
                            id,
                        );
                    }
                    self.drag_text = (action != TextPointerAction::AddCaret).then_some(id);
                    self.drag_slider = None;
                } else if let Some(id) = hit_slider {
                    self.last_text_click = None;
                    redraw |= self.app.pointer_focus(Some(id));
                    redraw |= self.app.dispatch_slider_pointer(id, p);
                    self.drag_slider = Some(id);
                    self.drag_text = None;
                } else {
                    self.last_text_click = None;
                    // Click-to-focus, the browser way (SOUL §6.3): a
                    // press on a focusable widget focuses it; a press
                    // on anything else (or nothing) blurs — `focus`
                    // filters non-focusable targets down to a blur.
                    // A press on a window's plain body leaves the focus the
                    // activation just gave it, instead of blurring it.
                    if !activated || self.app.pointer_focus_target(hit).is_some() {
                        redraw |= self.app.pointer_focus(hit);
                    }
                    redraw |= activated;
                    self.backdrop_press = None;
                    if !self.app.begin_drag(p) {
                        let backdrop = hit.filter(|&id| {
                            matches!(
                                self.app.scene().node(id).map(|n| n.kind),
                                Some(WidgetKind::DialogLayer | WidgetKind::SpotlightLayer)
                            )
                        });
                        if backdrop.is_some() {
                            // Dismissal waits for the release.
                            self.backdrop_press = backdrop;
                        } else if let Some(id) = hit {
                            // A menu button opens its menu through the app,
                            // which anchors it; the widget click alone has
                            // no menu to open.
                            redraw |= if schnellui::widgets::context_menu_trigger_source(
                                &self.app.widgets,
                                id,
                            )
                            .is_some()
                            {
                                // The button takes focus, without a ring, so
                                // the keys reach the menu and not a terminal
                                // that held focus: Down walks its rows, Esc
                                // closes it.
                                let focused = self.app.focus_after_replacement(id, false);
                                focused | self.app.dispatch_click(id)
                            } else {
                                // A submit button's form submits now, not at
                                // the next frame: two clicks inside one frame
                                // submit twice, as two clicks a frame apart do.
                                schnellui::widgets::dispatch_click(
                                    &self.app.widgets.clone(),
                                    self.app.scene_mut(),
                                    id,
                                ) | self.app.run_pending_submit()
                            };
                        }
                    }
                }
                if redraw {
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
            } else {
                let active_changed = self.app.set_active_interaction(None);
                self.app.end_dialog_pointer();
                self.drag_text = None;
                self.drag_slider = None;
                let backdrop_press = self.backdrop_press.take();
                let mut backdrop_dismissed = false;
                if let Some(layer) = backdrop_press {
                    let hit = schnellui::widgets::hit_test(
                        &self.app.widgets.clone(),
                        self.app.scene(),
                        p,
                    );
                    if hit == Some(layer) {
                        backdrop_dismissed = schnellui::widgets::dispatch_click(
                            &self.app.widgets.clone(),
                            self.app.scene_mut(),
                            layer,
                        );
                    }
                }
                let release = self.app.end_drag(p);
                self.trace_with(
                    "content_drag_release",
                    |_| json!({ "result": debug_label(release) }),
                );
                let proximity_changed = self.app.update_pointer_proximity(p);
                match release {
                    UiDragRelease::None => {}
                    UiDragRelease::Click(id) => {
                        if schnellui::widgets::dispatch_click(
                            &self.app.widgets.clone(),
                            self.app.scene_mut(),
                            id,
                        ) | self.app.run_pending_submit()
                        {
                            if let Some(w) = &self.window {
                                w.request_redraw();
                            }
                        }
                    }
                    UiDragRelease::Drop { .. } => {
                        if let Some(w) = &self.window {
                            w.request_redraw();
                        }
                    }
                }
                if active_changed || proximity_changed || backdrop_dismissed {
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
            }
            let interaction = self.interaction_snapshot(p);
            self.trace_with("pointer_button_result", |_| {
                json!({
                    "route": "widgets",
                    "state": debug_label(state),
                    "completed": true,
                    "interaction": interaction,
                })
            });
        }
        EventTail::Normal
    }

    pub(super) fn on_mouse_wheel(&mut self, delta: MouseScrollDelta) -> EventTail {
        if self.touch_owns_pointer() {
            return EventTail::Skip;
        }
        self.yield_touch_to_mouse();
        // A reveal an edit queued for the next frame runs first, or it would
        // run after this wheel and scroll back. A resize or a rebuild not laid
        // out yet is laid out first, so the wheel finds the viewport where it
        // is and stops at the end it has now.
        self.app.settle_before_scroll();
        let mut tail = EventTail::Normal;
        let scale = self.app.scale();
        let p = self.cursor_logical();
        let raw_delta = match delta {
            MouseScrollDelta::LineDelta(x, y) => RawWheelDelta::Lines { x, y },
            MouseScrollDelta::PixelDelta(pos) => RawWheelDelta::Pixels {
                x: pos.x as f32 / scale,
                y: pos.y as f32 / scale,
            },
        };
        let result = self.app.dispatch_focused_pointer(
            p,
            self.held_modifiers(),
            RawPointerAction::Wheel(raw_delta),
            false,
        );
        if self.apply_focused_input_result(result) {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            return EventTail::Skip;
        }
        if self.app.dismiss_context_menu() {
            // Closing the menu takes its hover with it; the pointer is still
            // over the control it came from.
            let rest = self.resting_pointer();
            let _ = self.app.update_pointer_proximity(rest);
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            return EventTail::Skip;
        }
        // Sign convention (SOUL §3.2 scroll): winit's vertical scroll is
        // **positive when the wheel moves up** (content travels down toward
        // the top). schnellui's offset grows as the content scrolls *up*
        // (revealing what's below), so we negate winit's y — a wheel-down
        // gesture increases the offset. `LineDelta` is in notches (one
        // SCROLL_STEP each); `PixelDelta` is physical px → logical (÷ scale).
        let dy = match delta {
            MouseScrollDelta::LineDelta(_, y) => -y * crate::SCROLL_STEP,
            MouseScrollDelta::PixelDelta(pos) => -(pos.y as f32) / scale,
        };
        // An open dropdown or combo list takes the wheel before the page does:
        // it scrolls the list under the pointer, or closes on a wheel elsewhere.
        // The check walks the overlay roots, not the tree.
        if let Some(changed) = self.app.wheel_on_open_list(p, dy) {
            if changed {
                // Closing is a structural update: fold it in, then hand hover
                // to whatever is under the pointer now.
                self.poll_remount();
                let rest = self.resting_pointer();
                let _ = self.app.update_pointer_proximity(rest);
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            return EventTail::Skip;
        }
        // The deepest scroll viewport gets the wheel first. If it cannot
        // move at that edge, routing walks upward to a scroll ancestor.
        if schnellui::widgets::dispatch_wheel_at(
            &self.app.widgets.clone(),
            self.app.scene_mut(),
            p,
            dy,
        ) {
            // A scroll callback may request an expensive virtualized
            // subtree replacement. Leave it pending until the native
            // redraw so wheel events already queued by the compositor
            // can overwrite application state first; the redraw then
            // builds only the newest window instead of synchronously
            // chasing every intermediate one.
            tail = EventTail::UpdateDeferred;
            // The content moved under a pointer that did not: hover goes to
            // whatever is under it now, as a browser does after a scroll.
            let rest = self.resting_pointer();
            let _ = self.app.update_pointer_proximity(rest);
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        tail
    }

    /// The window moved to a monitor with another scale factor, or the
    /// monitor's changed. The app's scale follows by the same ratio: an app
    /// that can rebuild its tree (a `mount_themed*` app) does so at the new
    /// scale, and the window system then resizes the window by that ratio, so
    /// the logical size and the layout stay. An app that cannot rebuild keeps
    /// its scale; the returned physical size asks the window to keep its size
    /// in pixels too, so the logical size stays for it as well.
    pub(super) fn on_scale_factor_changed(
        &mut self,
        scale_factor: f64,
    ) -> Option<PhysicalSize<u32>> {
        let old = if self.window_scale > 0.0 {
            self.window_scale
        } else {
            f64::from(self.app.scale())
        };
        if !(scale_factor.is_finite() && scale_factor > 0.0) {
            return None;
        }
        self.window_scale = scale_factor;
        if (scale_factor - old).abs() < 1e-9 {
            return None;
        }
        self.reset_touch();
        self.dpi_ratio *= scale_factor / old;
        let target = self.app.scale() * (scale_factor / old) as f32;
        let _ = self.app.dismiss_context_menu();
        if !self.app.rescale(target) {
            let size = self.app.size();
            let scale = self.app.scale();
            return Some(PhysicalSize::new(
                (size.width * scale).round().max(1.0) as u32,
                (size.height * scale).round().max(1.0) as u32,
            ));
        }
        if let Some(r) = &mut self.renderer {
            r.set_scale(self.app.scale());
            r.set_clear_color(self.app.clear_color());
            r.invalidate_atlases();
            self.glyph_atlas_id = self.app.atlas.id();
        }
        let _ = self.app.settle_frame();
        // The rebuilt app knows no pointer yet, and the cursor's logical
        // position moved with the scale: hover goes to what is under it now,
        // or the next layout change has no resting pointer to refresh.
        let pointer = self.resting_pointer();
        let _ = self.app.update_pointer_proximity(pointer);
        self.accessibility_full_update_pending = true;
        if let Some(w) = &self.window {
            w.request_redraw();
        }
        None
    }

    pub(super) fn on_resized(&mut self, size: PhysicalSize<u32>) -> EventTail {
        let _ = self.app.dismiss_context_menu();
        // Before the remount hook sees the new size, so the view it builds
        // knows whether the window is maximized.
        self.note_window_maximized();
        let (pw, ph) = (size.width.max(1), size.height.max(1));
        if let Some(r) = &mut self.renderer {
            r.resize(pw, ph);
        }
        let scale = self.app.scale();
        self.app.resize(pw as f32 / scale, ph as f32 / scale);
        self.note_geometry(size, None);
        self.accessibility_full_update_pending = true;
        if let Some(w) = &self.window {
            w.request_redraw();
        }
        EventTail::Normal
    }

    /// The window moved: its position is part of the geometry the app saves.
    pub(super) fn on_moved(&mut self, position: winit::dpi::PhysicalPosition<i32>) -> EventTail {
        let Some(window) = &self.window else {
            return EventTail::Skip;
        };
        // A move carries only the position. Platforms send it before the
        // `Resized` of the same change (Windows WM_WINDOWPOSCHANGED, X11
        // ConfigureNotify), when the inner size is already the maximized one
        // but the maximized flag is not refreshed yet, so the size stays the
        // tracked one.
        let mut seen = self.observed_geometry(window.inner_size(), Some(position));
        if let Some(current) = self.multi.geometry.current() {
            seen.size = current.size;
        }
        self.multi.geometry.observe(Instant::now(), seen);
        EventTail::Skip
    }

    pub(super) fn on_redraw_requested(&mut self) -> EventTail {
        let _ = self.run_touch_timers();
        // Fold the newest structural update into this frame before
        // producing pixels. Polling again below would consume a later
        // update after rendering and make the displayed tree chase one
        // frame behind the controller.
        self.poll_remount();
        self.sync_window_title();
        self.sync_window_decorations();
        if self.app.advance_theme_transition() {
            self.sync_renderer_after_theme_rebuild();
        }
        // Reconcile the surface to the window's *true* current size before
        // producing pixels. A `Resized` event can arrive after (or be
        // coalesced around) a redraw, and fractional-scaling compositors can
        // hand back a size that drifts from the last `Resized` by a pixel or
        // two; either way a render against the stale config presents a
        // wrong-extent buffer — the garbage strip along the top and the dark
        // bands down the right/bottom the user saw (SOUL §8 resize path).
        // `resize` early-returns when unchanged, so this is free in the
        // steady state (Directive #3 — still purely reactive).
        if let (Some(w), Some(r)) = (self.window.as_ref(), self.renderer.as_mut()) {
            let size = w.inner_size();
            let (pw, ph) = (size.width.max(1), size.height.max(1));
            if r.size() != (pw, ph) {
                r.resize(pw, ph);
                let scale = self.app.scale();
                self.app.resize(pw as f32 / scale, ph as f32 / scale);
                self.accessibility_full_update_pending = true;
            }
        }
        // The one place pixels and native semantics are produced.
        self.redraw();
        // The first presented frame is when the app counts as started. Later
        // frames pay one atomic load.
        if self.window.is_some() {
            crate::platform::notify_ready();
        }
        // A slow frame may finish after the deadline that requested it.
        // Rebase animation pacing on completion so it still yields to
        // input instead of immediately starting another expensive frame.
        let frame_finished = Instant::now();
        rebase_redraw_after_frame(
            &mut self.animation_deadline,
            Some(ANIMATION_REDRAW_INTERVAL),
            frame_finished,
        );
        rebase_redraw_after_frame(
            &mut self.interval_deadline,
            self.app.redraw_interval,
            frame_finished,
        );
        EventTail::UpdatePolled
    }
}

pub(super) fn raw_capture_target_survives(previous: &App, replacement: &App) -> bool {
    previous
        .focused_input_semantics()
        .is_some_and(|(role, name)| {
            let Some(name) = name else {
                return false;
            };
            let role = schnellui::a11y::Role::from_u16(role);
            replacement
                .find_widget(role, Some(&name))
                .and_then(|target| replacement.scene().a11y(target))
                .is_some_and(|target| {
                    replacement.has_focused_input_binding(target.role, target.name.as_deref())
                })
        })
}
