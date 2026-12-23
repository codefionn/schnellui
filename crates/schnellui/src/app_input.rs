use super::*;

impl App {
    // --- test-signal registry (SOUL §7) ---

    /// Registers a named setter so `set_signal(name, …)` drives the underlying
    /// signal (SOUL §7). Widgets/scenarios call this at mount for each named slot.
    pub fn register_signal(
        &mut self,
        name: impl Into<String>,
        setter: impl FnMut(TestValue) + 'static,
    ) {
        self.test_registry.insert(name.into(), Box::new(setter));
    }

    /// Injects a value into a named signal via the registry (SOUL §7). Returns
    /// `true` if the name was registered. Does **not** itself run a frame — the
    /// caller calls [`App::frame`] to observe the effect (SOUL §7.5 synchronous
    /// drive step).
    pub fn set_signal(&mut self, name: &str, value: impl Into<TestValue>) -> bool {
        if let Some(setter) = self.test_registry.get_mut(name) {
            setter(value.into());
            true
        } else {
            false
        }
    }

    /// The registered test-signal names (diagnostics).
    pub fn signal_names(&self) -> impl Iterator<Item = &str> {
        self.test_registry.keys().map(|s| s.as_str())
    }

    /// Registers an application keyboard shortcut, replacing any handler
    /// already assigned to the same chord.
    pub fn register_shortcut(&mut self, shortcut: Shortcut, mut handler: impl FnMut() + 'static) {
        self.shortcut_registry.insert(
            shortcut.normalized(),
            Box::new(move || {
                handler();
                true
            }),
        );
    }

    /// Registers an application shortcut whose handler may decline. A handler
    /// that returns `false` leaves the chord to the focused widget, so Ctrl+Z
    /// can still undo in a text field while the application has nothing to
    /// undo. Replaces any handler already assigned to the same chord.
    pub fn register_shortcut_if(
        &mut self,
        shortcut: Shortcut,
        handler: impl FnMut() -> bool + 'static,
    ) {
        self.shortcut_registry
            .insert(shortcut.normalized(), Box::new(handler));
    }

    /// Registers what Escape does when nothing else takes it: after a drag in flight, an open
    /// menu, an open list and the top dialog. The handler returns whether it acted, and the
    /// app keeps it across a host remount. It replaces any earlier one.
    pub fn register_escape_handler(&mut self, handler: impl FnMut() -> bool + 'static) {
        self.escape_handler = Some(Box::new(handler));
    }

    /// Registers the handler for the mouse's back and forward buttons and the
    /// keyboard's browser back and forward keys, replacing any earlier one. A
    /// focused raw surface under the pointer gets the buttons first. The
    /// handler returns whether it moved.
    pub fn register_navigation_handler(
        &mut self,
        handler: impl FnMut(Navigation) -> bool + 'static,
    ) {
        self.navigation_handler = Some(Box::new(handler));
    }

    /// Dispatches one step back or forward. Returns `true` when the
    /// registered handler moved.
    pub fn dispatch_navigation(&mut self, navigation: Navigation) -> bool {
        self.navigation_handler
            .as_mut()
            .is_some_and(|handler| handler(navigation))
    }

    /// Registers a raw-key handler for a focused widget identified by its
    /// accessible role and optional name. The handler runs before built-in
    /// widget editing, activation, and page scrolling and returns whether it
    /// consumed the key.
    pub fn register_focused_key_handler(
        &mut self,
        role: a11y::Role,
        name: Option<&str>,
        handler: impl for<'a> FnMut(UiKey<'a>) -> bool + 'static,
    ) {
        self.focused_key_bindings.push(FocusedKeyBinding {
            role: role.as_u16(),
            name: name.map(str::to_owned),
            handler: Box::new(handler),
        });
    }

    /// Calls `observer` with `true` when the window gains the focus and `false` when it
    /// loses it, whichever widget holds the keyboard, or none.
    pub fn on_window_focus(&mut self, observer: impl FnMut(bool) + 'static) {
        self.window_focus_observer = Some(Box::new(observer));
    }

    /// Registers a full-fidelity input handler for a focused widget identified
    /// by accessible role and optional name.
    ///
    /// The handler receives both key states (including modifier keys and
    /// repeats), captured pointer input, widget/window focus transitions, IME
    /// composition and terminal-style clipboard requests. It runs before the
    /// compatibility [`register_focused_key_handler`](Self::register_focused_key_handler)
    /// and built-in widget behavior.
    pub fn register_focused_input_handler(
        &mut self,
        role: a11y::Role,
        name: Option<&str>,
        handler: impl FnMut(FocusedInputEvent) -> FocusedInputResult + 'static,
    ) {
        self.focused_input_bindings.push(FocusedInputBinding {
            role: role.as_u16(),
            name: name.map(str::to_owned),
            handler: Box::new(handler),
        });
    }

    /// Registers a dynamic pointer cursor for the semantic widget subtree.
    ///
    /// Built-in capture and control cursors retain priority. The provider is
    /// queried only while the pointer hits this widget or one of its children,
    /// so leaving an embedded surface immediately restores SchnellUI's cursor.
    /// Returns `false` when no matching widget exists in the current mount.
    pub fn register_cursor_provider(
        &mut self,
        role: a11y::Role,
        name: Option<&str>,
        provider: impl Fn() -> widgets::CursorIcon + 'static,
    ) -> bool {
        let Some(widget) = self.find_widget(role, name) else {
            return false;
        };
        self.cursor_bindings.push(CursorBinding {
            widget,
            provider: Box::new(provider),
        });
        true
    }

    /// Registers a dynamic pointer cursor for the subtree of whichever widget
    /// has `role` and `name`, matched on each query like
    /// [`App::register_focused_input_handler`], so the provider keeps working
    /// after the widget is rebuilt or only appears later. Bindings by widget
    /// from [`App::register_cursor_provider`] come first.
    pub fn register_named_cursor_provider(
        &mut self,
        role: a11y::Role,
        name: Option<&str>,
        provider: impl Fn() -> widgets::CursorIcon + 'static,
    ) {
        self.named_cursor_bindings.push(NamedCursorBinding {
            role: role.as_u16(),
            name: name.map(str::to_owned),
            provider: Box::new(provider),
        });
    }

    /// Enables or disables continuous native redraws for streaming content.
    pub fn set_continuous_redraw(&mut self, enabled: bool) {
        self.continuous_redraw = enabled;
    }

    /// Makes Escape close the native window when no context menu or dialog
    /// takes it. Off by default: Escape then reaches the focused widget like
    /// any other key.
    pub fn set_escape_exits(&mut self, enabled: bool) {
        self.escape_exits = enabled;
    }

    pub(crate) fn escape_exits(&self) -> bool {
        self.escape_exits
    }

    /// Calls `observer` for every pointer, touch, key or IME event the native window host
    /// receives, before the app handles it. Embedders use it to tell when the person last
    /// touched the window, for an idle lock. It sees no event of the headless paths.
    pub fn set_input_observer(&mut self, observer: impl FnMut() + 'static) {
        self.input_observer = Some(Box::new(observer));
    }

    /// Calls `observer` with the window's `HWND` as an integer once the native window exists.
    /// Windows only: other systems never call it. Platform dialogs such as Windows Hello need
    /// the handle of the window that owns them.
    pub fn set_native_window_observer(&mut self, observer: impl FnMut(isize) + 'static) {
        self.native_window_observer = Some(Box::new(observer));
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn note_native_window(&mut self, handle: isize) {
        if let Some(observer) = self.native_window_observer.as_mut() {
            observer(handle);
        }
    }

    pub(crate) fn note_input(&mut self) {
        if let Some(observer) = self.input_observer.as_mut() {
            observer();
        }
    }

    /// Requests periodic native redraws at a bounded cadence. Unlike continuous
    /// redraw this lets the event loop sleep between frames.
    pub fn set_redraw_interval(&mut self, interval: Option<Duration>) {
        self.redraw_interval = interval.filter(|interval| !interval.is_zero());
    }

    /// Returns a thread-safe handle that wakes and redraws the native window.
    /// Calls made before window startup are harmless.
    pub fn redraw_signal(&self) -> RedrawSignal {
        self.redraw_signal.clone()
    }

    /// Supplies the title used by the built-in native window host. The provider
    /// is polled during redraw and the platform title is updated only when its
    /// value changes. Without a provider, the title passed to
    /// [`App::run_windowed`] remains in effect.
    pub fn set_window_title_provider(&mut self, provider: impl FnMut() -> String + 'static) {
        self.window_title_provider = Some(Box::new(provider));
    }

    /// Opens the native window with the system's title bar and border, or
    /// without them when `decorated` is `false`. An undecorated window has no
    /// frame to drag or close, so the app draws its own controls. Set before
    /// [`App::run_windowed`] to open the window that way; a remount that sets
    /// it applies the new value to the open window. Windows are decorated by
    /// default. [`crate::platform::windows_always_undecorated`] says whether the
    /// system would draw a frame at all.
    pub fn set_window_decorations(&mut self, decorated: bool) {
        self.window_decorations = Some(Box::new(move || decorated));
    }

    /// Like [`App::set_window_decorations`], with a source polled during
    /// redraw, such as a signal read. The platform window changes only when
    /// the value does.
    pub fn set_window_decorations_provider(&mut self, provider: impl FnMut() -> bool + 'static) {
        self.window_decorations = Some(Box::new(provider));
    }

    /// Says where a press of the primary button moves a window opened without
    /// the system frame ([`App::set_window_decorations`]), such as the empty
    /// part of the app's own title bar. `area` gets the logical point. A press
    /// there that lands on a control (a button, a tab, a field) or in an overlay
    /// still goes to it; one on empty space, text or an icon hands the move to
    /// the window system, and a second press soon after maximizes the window
    /// or gives it its former size back. Without the system frame the host also
    /// resizes the window from a thin band along its edges.
    pub fn set_window_move_area(&mut self, area: impl FnMut(scene::Point) -> bool + 'static) {
        self.window_move_area = Some(Box::new(area));
    }

    /// Whether `p` lies where [`App::set_window_move_area`] moves the window.
    pub(crate) fn in_window_move_area(&mut self, p: scene::Point) -> bool {
        self.window_move_area.as_mut().is_some_and(|area| area(p))
    }

    /// Whether the native window should wear the system's frame now.
    pub(crate) fn window_decorated(&mut self) -> bool {
        self.window_decorations
            .as_mut()
            .is_none_or(|decorated| decorated())
    }

    /// Dispatches one resolved application shortcut. Returns `true` when a
    /// handler was registered for the chord and took it.
    pub fn dispatch_shortcut(&mut self, shortcut: Shortcut) -> bool {
        let Some(handler) = self.shortcut_registry.get_mut(&shortcut.normalized()) else {
            return false;
        };
        handler()
    }

    pub(crate) fn dispatch_focused_key_handler(&mut self, key: UiKey<'_>) -> bool {
        // Handlers registered for the focused widget's name come before those
        // for its whole role, and a handler that declines the key passes it
        // on to the next one that matches. Matching borrows the focused
        // node's name, so routing a key to a terminal never copies it.
        let Some(id) = self.focused_widget() else {
            return false;
        };
        for named in [true, false] {
            for index in 0..self.focused_key_bindings.len() {
                let binding = &self.focused_key_bindings[index];
                if binding.name.is_some() != named {
                    continue;
                }
                let matches = self
                    .scene
                    .a11y(id)
                    .is_some_and(|a| binding_matches(binding.role, binding.name.as_deref(), a));
                if matches && (self.focused_key_bindings[index].handler)(key) {
                    return true;
                }
            }
        }
        false
    }

    /// Offers an event to the full-fidelity handler registered for the current
    /// focused widget. This public path makes raw surfaces fully testable without
    /// starting a native event loop.
    pub fn dispatch_focused_input(&mut self, event: FocusedInputEvent) -> FocusedInputResult {
        if let FocusedInputEvent::Focus(
            focus @ (RawFocusEvent::WindowGained | RawFocusEvent::WindowLost),
        ) = event
        {
            if let Some(observer) = self.window_focus_observer.as_mut() {
                observer(focus == RawFocusEvent::WindowGained);
            }
        }
        let index = self
            .focused_widget()
            .and_then(|id| self.scene.a11y(id))
            .and_then(|a| self.focused_input_binding_index(a.role, a.name.as_deref()));
        match index {
            Some(index) => (self.focused_input_bindings[index].handler)(event),
            None => FocusedInputResult::Ignored,
        }
    }

    /// Delivers one input-method event. A raw surface with a full-fidelity
    /// handler gets it as is. A focused text field shows a preedit inline at
    /// its caret, underlined, and changes nothing else until a commit types
    /// its text, as typed keys do. `Disabled` and an empty preedit end the
    /// display.
    pub fn dispatch_ime(&mut self, ime: RawImeEvent) -> FocusedInputResult {
        if self
            .focused_input_semantics()
            .is_some_and(|(role, name)| self.has_focused_input_binding(role, name.as_deref()))
        {
            return self.dispatch_focused_input(FocusedInputEvent::Ime(ime));
        }
        let handled = |changed: bool| {
            if changed {
                FocusedInputResult::Handled
            } else {
                FocusedInputResult::Ignored
            }
        };
        match ime {
            RawImeEvent::Enabled => FocusedInputResult::Ignored,
            RawImeEvent::Disabled => handled(self.show_preedit("", None)),
            RawImeEvent::Preedit { text, cursor } => handled(self.show_preedit(&text, cursor)),
            RawImeEvent::Commit(text) => {
                if self.ime_area().is_none() {
                    return FocusedInputResult::Ignored;
                }
                // A commit ends the composition even when it types nothing.
                let ended = self.show_preedit("", None);
                let text: String = text.chars().filter(|ch| !ch.is_control()).collect();
                handled(
                    (!text.is_empty() && self.dispatch_key_inner(UiKey::Char(&text), true)) | ended,
                )
            }
        }
    }

    /// Shows (or, when `text` is empty, ends) the composition of the focused
    /// text field. `false` when nothing changed or no text field has focus.
    pub(super) fn show_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) -> bool {
        let Some(id) = self.focused_widget() else {
            return false;
        };
        schnellui::widgets::dispatch_preedit(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            id,
            text,
            cursor,
        )
    }

    /// Where the input method's window belongs: the focused text field, or
    /// the focused raw surface that takes input-method events. While a text
    /// field composes, the box of the composition's cursor instead, so the
    /// candidate list sits under what is being typed. `None` when focus is on
    /// anything else, so the host turns the input method off.
    pub fn ime_area(&self) -> Option<scene::Rect> {
        let id = self.focused_widget()?;
        let text_field = matches!(
            self.scene.node(id).map(|n| n.kind),
            Some(WidgetKind::TextInput | WidgetKind::TextArea)
        );
        let raw_surface = self
            .focused_input_semantics()
            .is_some_and(|(role, name)| self.has_focused_input_binding(role, name.as_deref()));
        if text_field {
            // Read-only areas still take focus for selection and copying.
            if !raw_surface
                && self.scene.a11y(id).is_some_and(|a| {
                    !a11y::ActionFlags(a.actions).contains(a11y::ActionFlags::SET_VALUE)
                        || a11y::StateFlags(a.state).contains(a11y::StateFlags::DISABLED)
                })
            {
                return None;
            }
            if let Some(cursor) = schnellui::widgets::preedit_box(&self.widgets, &self.scene, id) {
                return Some(cursor);
            }
        }
        (text_field || raw_surface).then(|| self.scene.composited_rect(id))
    }

    /// What the focused field asks the input method for: [`ImePurpose::Password`]
    /// on a password field, [`ImePurpose::Normal`] everywhere else. A raw
    /// surface that takes input-method events gets `Normal`.
    pub fn ime_purpose(&self) -> ImePurpose {
        let password = self
            .focused_widget()
            .and_then(|id| self.scene.a11y(id))
            .is_some_and(|a| a.role == a11y::Role::PasswordInput.as_u16());
        if password {
            ImePurpose::Password
        } else {
            ImePurpose::Normal
        }
    }

    fn focused_input_binding_index(&self, role: u16, name: Option<&str>) -> Option<usize> {
        self.focused_input_bindings.iter().position(|binding| {
            binding.role == role
                && binding
                    .name
                    .as_deref()
                    .is_none_or(|expected| name == Some(expected))
        })
    }

    pub(crate) fn focused_input_semantics(&self) -> Option<(u16, Option<String>)> {
        self.focused_widget()
            .and_then(|id| self.scene.a11y(id))
            .map(|a| (a.role, a.name.clone()))
    }

    pub(crate) fn has_focused_input_binding(&self, role: u16, name: Option<&str>) -> bool {
        self.focused_input_bindings.iter().any(|binding| {
            binding.role == role
                && binding
                    .name
                    .as_deref()
                    .is_none_or(|expected| name == Some(expected))
        })
    }

    pub(crate) fn dispatch_focused_input_to(
        &mut self,
        role: u16,
        name: Option<&str>,
        event: FocusedInputEvent,
    ) -> FocusedInputResult {
        self.focused_input_bindings
            .iter_mut()
            .find(|binding| {
                binding.role == role
                    && binding
                        .name
                        .as_deref()
                        .is_none_or(|expected| name == Some(expected))
            })
            .map_or(FocusedInputResult::Ignored, |binding| {
                (binding.handler)(event)
            })
    }

    pub(crate) fn dispatch_focused_pointer(
        &mut self,
        window_position: Point,
        modifiers: RawModifiers,
        action: RawPointerAction,
        captured: bool,
    ) -> FocusedInputResult {
        let Some(target) = self.focused_widget() else {
            return FocusedInputResult::Ignored;
        };
        self.dispatch_pointer_to(target, window_position, modifiers, action, captured)
    }

    pub(crate) fn dispatch_hover_pointer(
        &mut self,
        window_position: Point,
        modifiers: RawModifiers,
    ) -> FocusedInputResult {
        let target = schnellui::widgets::hit_test(&self.widgets, &self.scene, window_position)
            .and_then(|hit| self.focused_input_target_from(hit));
        let left = self.leave_hover_surface_unless(target, window_position, modifiers);
        let Some(target) = target else {
            return left;
        };
        self.hover_surface = Some(target);
        self.dispatch_pointer_to(
            target,
            window_position,
            modifiers,
            RawPointerAction::Move,
            false,
        )
    }

    /// Tells the surface under the last hover move that the pointer left
    /// it, unless it is `still` under it. Called with None when the pointer
    /// leaves the window.
    pub(crate) fn leave_hover_surface_unless(
        &mut self,
        still: Option<WidgetId>,
        window_position: Point,
        modifiers: RawModifiers,
    ) -> FocusedInputResult {
        let Some(previous) = self.hover_surface else {
            return FocusedInputResult::Ignored;
        };
        if still == Some(previous) {
            return FocusedInputResult::Ignored;
        }
        self.hover_surface = None;
        if self.scene.layout(previous).is_none() {
            return FocusedInputResult::Ignored;
        }
        // Captured, so the position outside its rect still reaches it.
        self.dispatch_pointer_to(
            previous,
            window_position,
            modifiers,
            RawPointerAction::Leave,
            true,
        )
    }

    pub(crate) fn dispatch_pointer_to(
        &mut self,
        target: WidgetId,
        window_position: Point,
        modifiers: RawModifiers,
        action: RawPointerAction,
        captured: bool,
    ) -> FocusedInputResult {
        let Some(index) = self
            .scene
            .a11y(target)
            .and_then(|a11y| self.focused_input_binding_index(a11y.role, a11y.name.as_deref()))
        else {
            return FocusedInputResult::Ignored;
        };
        let Some(layout) = self.scene.layout(target) else {
            return FocusedInputResult::Ignored;
        };
        let rect = layout.rect;
        let inside = window_position.x >= rect.x
            && window_position.y >= rect.y
            && window_position.x < rect.x + rect.width
            && window_position.y < rect.y + rect.height;
        if !captured && !inside {
            return FocusedInputResult::Ignored;
        }
        let position = Point {
            x: window_position.x - rect.x,
            y: window_position.y - rect.y,
        };
        (self.focused_input_bindings[index].handler)(FocusedInputEvent::Pointer(RawPointerEvent {
            position,
            window_position,
            modifiers,
            action,
        }))
    }

    pub(crate) fn focused_input_target_from(
        &self,
        target: scene::WidgetId,
    ) -> Option<scene::WidgetId> {
        let mut current = Some(target);
        while let Some(id) = current {
            if let Some(a11y) = self.scene.a11y(id) {
                let focusable = a11y::ActionFlags(a11y.actions).contains(a11y::ActionFlags::FOCUS);
                if focusable && self.has_focused_input_binding(a11y.role, a11y.name.as_deref()) {
                    return Some(id);
                }
            }
            current = self.scene.node(id).and_then(|node| node.parent);
        }
        None
    }
}

/// Whether a focused-widget binding for `role` and optional `name` applies to
/// the node described by `a11y`. Compares by borrow; nothing is copied.
fn binding_matches(role: u16, name: Option<&str>, a11y: &scene::A11yData) -> bool {
    role == a11y.role && name.is_none_or(|expected| a11y.name.as_deref() == Some(expected))
}
