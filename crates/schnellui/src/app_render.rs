use super::*;

impl App {
    // --- introspection outputs (SOUL §7) ---

    /// Renders one frame to an offscreen texture and writes a PNG to `path`
    /// (SOUL §7.2). Lazily creates the GPU renderer on first call.
    pub fn render_to_png(&mut self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let bytes = self.render_png_bytes().map_err(std::io::Error::other)?;
        std::fs::write(path, bytes)
    }

    /// Runs `render` against the cached headless renderer, creating it on first use,
    /// sized to the current physical viewport (`size × scale`, SOUL §7.1 `--scale`).
    /// The renderer's construction error when the chosen backend is unavailable.
    ///
    /// The one-shot determinism contract (SOUL §7.3): block until every async SVG
    /// rasterization has landed, so the single frame contains the images. A cached
    /// renderer is resized to the *current* viewport: a frame taken after
    /// [`App::resize`] must render at the new extent, not the one the renderer was
    /// first created at (SOUL §8 resize path). The resize is a no-op when unchanged.
    fn with_headless_renderer<R>(
        &mut self,
        render: impl FnOnce(&mut HeadlessRenderer, &Scene, &GlyphAtlas) -> R,
    ) -> Result<R, RendererError> {
        schnellui::widgets::settle_svg_rasters(&self.widgets, &mut self.scene);
        let (pw, ph) = self.render_size();
        let renderer = match self.renderer.as_mut() {
            Some(renderer) => renderer,
            None => self
                .renderer
                .insert(HeadlessRenderer::new(pw, ph, self.backend)?),
        };
        renderer.resize(pw, ph);
        renderer.set_scale(self.scale);
        renderer.set_clear_color(self.clear);
        Ok(render(renderer, &self.scene, &self.atlas))
    }

    pub(crate) fn render_size(&self) -> (u32, u32) {
        (
            (self.size.width * self.scale).round().max(1.0) as u32,
            (self.size.height * self.scale).round().max(1.0) as u32,
        )
    }

    /// Renders the current frame as encoded PNG bytes for the debug HTTP bridge.
    /// Fails with the renderer's error when the chosen backend is unavailable.
    pub(crate) fn render_png_bytes(&mut self) -> Result<Vec<u8>, RendererError> {
        self.with_headless_renderer(|r, scene, atlas| r.render_to_png(scene, atlas))
    }

    /// Renders one frame to tightly-packed RGBA8 bytes at the current **physical**
    /// size (`size × scale`), or `None` when the chosen [`Backend`] is unavailable
    /// (only an explicit [`Backend::Software`] can be: [`Backend::Auto`] falls back
    /// to the CPU renderer) so callers (tests) skip gracefully (SOUL §7.2). Lazily creates the renderer and keeps it
    /// sized to the viewport across [`App::resize`] (a grow event, §4). This is the
    /// byte-level oracle behind the retained==reconstructed equivalence check
    /// (SOUL §3.2): after any event sequence the retained app's pixels must equal a
    /// freshly-constructed app mounted directly in that end state.
    pub fn render_rgba8(&mut self) -> Option<Vec<u8>> {
        self.with_headless_renderer(|r, scene, atlas| r.render_rgba8(scene, atlas))
            .ok()
    }

    /// Renders the current scene to a window surface (opt-in windowed mode, SOUL §8).
    /// A disjoint borrow of the retained scene + glyph atlas, so the surface renderer
    /// can push any glyphs rasterized since the last frame (SOUL §3.2). Call after
    /// [`App::frame`]. This never runs on the headless PNG path (§7).
    pub fn render_to_surface(&mut self, renderer: &mut SurfaceRenderer) {
        renderer.render(&self.scene, &mut self.atlas);
    }

    /// Opens a native window and runs the winit event loop (opt-in, **non-headless** —
    /// SOUL §8). The window opens at the app's logical size × [`App::scale`] in physical
    /// pixels. This is a separate, explicit entry point: headless one-shot
    /// screenshotting (§7) is entirely unaffected and remains the default.
    /// The attached AccessKit adapter publishes the same retained semantic tree through
    /// AT-SPI on Linux, UI Automation on Windows, and NSAccessibility on macOS; native
    /// actions on all three platforms converge on [`App::dispatch_action`].
    ///
    /// **Redraw scheduling is reactive, never a busy loop** (SOUL Directive #3 spirit):
    /// the loop *waits* (`ControlFlow::Wait`) and only repaints when something changed.
    /// `RedrawRequested` runs [`App::frame`] then renders; a redraw is *requested* after
    /// a mouse click mutates a signal, after a window resize, and once on first show —
    /// nothing spins.
    ///
    /// - `RedrawRequested` → [`App::frame`] + render to the surface.
    /// - Pointer hover selects native cursors for enabled controls, text editing,
    ///   movable titlebars, and resize handles; captured titlebar/resize drags retain
    ///   their cursor until release.
    /// - Left mouse press → hit-test the cursor (physical→logical, ÷ scale) → the same
    ///   [`dispatch_click`](widgets::dispatch_click) handler an inbound AccessKit
    ///   `ActionRequest` fires (SOUL §6.3) → request a redraw. A press on a text
    ///   input focuses it and places the caret (Shift-click / drag extends the
    ///   selection); double-click selects a Unicode word and triple-click selects
    ///   a line, with following drags preserving that granularity; Alt-click
    ///   adds/removes a VS Code-style additional caret. A press on any other
    ///   focusable widget focuses it (browser click-to-focus); a press elsewhere
    ///   blurs.
    /// - Right mouse press on a configured widget opens its themed context menu
    ///   (editables default to Cut/Copy/Paste/Select All). The keyboard Context
    ///   Menu key and Shift+F10 open the same menu; Escape, an outside press,
    ///   scrolling, or resizing dismisses it.
    /// - Keyboard → **standard browser controls** via [`App::dispatch_key`]
    ///   (SOUL §6.3): Tab / Shift+Tab walk the a11y tab order; Enter / Space
    ///   activate the focused control (button ← both, link ← Enter,
    ///   checkbox/switch/radio ← Space, tabs/items/rows/dropdowns ← both); arrows
    ///   adjust a focused slider (PageUp/PageDown ±10 steps, Home/End min/max) and
    ///   move+select within a focused radio group; the focused text input/area
    ///   takes typing, Backspace/Delete, arrows/Home/End (Shift extends the
    ///   selection, Ctrl jumps words), select-all, and native clipboard
    ///   copy/cut/paste shortcuts; everything left scrolls the enclosing (or
    ///   first) scroll viewport — arrows a notch,
    ///   PageUp/PageDown/Space a page (Shift+Space back), Home/End to the ends.
    /// - `Esc` requests dismissal of the top-most dialog; with no dialog it exits.
    ///   `CloseRequested` always exits cleanly.
    /// - Window resize → reconfigure the surface + relayout at the new logical size
    ///   (coarse — see [`App::resize`]).
    ///
    /// **`SCHNELLUI_AUTOCLOSE_MS=<n>`**: if set, the loop auto-exits after `n`
    /// milliseconds (scheduled via a `ControlFlow::WaitUntil` wake, so it stays
    /// reactive). This exists so an agent or CI can smoke-test windowed mode without a
    /// human closing the window — e.g.
    /// `SCHNELLUI_AUTOCLOSE_MS=2000 counter --scenario counter_zero --windowed`.
    ///
    /// `SCHNELLUI_HEADLESS_WINDOWED=1` selects a persistent offscreen host for this
    /// method and every `run_windowed_with*` variant. It preserves input handlers,
    /// update hooks, and timers without a native window or system clipboard.
    /// Debug instrumentation is required to inspect, drive, screenshot, and quit.
    pub fn run_windowed(self, title: &str) -> Result<(), Box<dyn std::error::Error>> {
        windowed::run(self, title, None)
    }

    /// Runs a persistent offscreen host controlled through the debug server.
    /// This does not create a native window or contact the system clipboard.
    /// The same mode is selected for every `run_windowed*` variant when
    /// `SCHNELLUI_HEADLESS_WINDOWED=1` is set.
    pub fn run_headless_windowed(self, title: &str) -> Result<(), Box<dyn std::error::Error>> {
        windowed::run_headless(self, title, None)
    }

    /// Like [`App::run_windowed`], with a compatibility whole-app **remount hook**.
    /// This coarse API remains useful for switching unrelated screens. Hosts with
    /// local structural updates should use
    /// [`App::run_windowed_with_viewport_updates`] and [`SubtreeReplacement`]. After
    /// after input events, the loop polls `remount` (scroll input is folded at
    /// the next native redraw so queued offsets coalesce); when it returns
    /// `Some(new_app)`, the new tree takes over the existing window and surface: the
    /// renderer's scale/clear follow the new app, its deterministic glyph atlas is
    /// reconciled against the resident GPU texture, the new tree is laid out at the
    /// window's **current** size, and a redraw is requested.
    /// Return `None` from the hook in the steady state — polling is then free.
    pub fn run_windowed_with(
        self,
        title: &str,
        mut remount: impl FnMut() -> Option<App> + 'static,
    ) -> Result<(), Box<dyn std::error::Error>> {
        windowed::run(
            self,
            title,
            Some(Box::new(move |_| {
                crate::app_new::claim_remount_engine(&mut remount)
                    .map(Remount::unspecified)
                    .map(|replacement| WindowUpdate::Remount(Box::new(replacement)))
            })),
        )
    }

    /// Like [`App::run_windowed_with`], but supplies the current logical viewport
    /// size whenever the remount hook is polled. Responsive static view trees can
    /// use this to rebuild geometry after a native window resize.
    pub fn run_windowed_with_viewport(
        self,
        title: &str,
        remount: impl FnMut(scene::Size) -> Option<App> + 'static,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut remount = remount;
        windowed::run(
            self,
            title,
            Some(Box::new(move |viewport| {
                crate::app_new::claim_remount_engine(|| remount(viewport))
                    .map(Remount::unspecified)
                    .map(|replacement| WindowUpdate::Remount(Box::new(replacement)))
            })),
        )
    }

    /// Like [`App::run_windowed_with`], but every replacement carries a stable
    /// reason into the interaction trace.
    pub fn run_windowed_with_reasoned_remount(
        self,
        title: &str,
        mut remount: impl FnMut() -> Option<Remount> + 'static,
    ) -> Result<(), Box<dyn std::error::Error>> {
        windowed::run(
            self,
            title,
            Some(Box::new(move |_| {
                crate::app_new::claim_remount_engine(&mut remount)
                    .map(|replacement| WindowUpdate::Remount(Box::new(replacement)))
            })),
        )
    }

    /// Viewport-aware variant of [`App::run_windowed_with_reasoned_remount`].
    pub fn run_windowed_with_viewport_reasoned_remount(
        self,
        title: &str,
        remount: impl FnMut(scene::Size) -> Option<Remount> + 'static,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut remount = remount;
        windowed::run(
            self,
            title,
            Some(Box::new(move |viewport| {
                crate::app_new::claim_remount_engine(|| remount(viewport))
                    .map(|replacement| WindowUpdate::Remount(Box::new(replacement)))
            })),
        )
    }

    /// Runs the native host with a viewport-aware structural update callback.
    ///
    /// Unlike the compatibility `run_windowed_with*` hooks, this callback may
    /// yield [`WindowUpdate::Subtrees`] to rebuild only referenced branches.
    pub fn run_windowed_with_viewport_updates(
        self,
        title: &str,
        updates: impl FnMut(scene::Size) -> Option<WindowUpdate> + 'static,
    ) -> Result<(), Box<dyn std::error::Error>> {
        windowed::run(self, title, Some(Box::new(updates)))
    }

    /// A viewport-aware remount hook for views whose geometry is computed from
    /// the window size (fixed-size charts, canvases): it yields `None` while the
    /// window is still the size the app was mounted at, and `build(width, height)`
    /// with the new logical size once it changes. For
    /// [`App::run_windowed_with_viewport`]. State the views own is the
    /// caller's to carry; prefer layout that adapts (`fill`, `fit_parent`) where
    /// it can.
    pub fn rebuild_on_resize(
        mounted: (u32, u32),
        mut build: impl FnMut(u32, u32) -> App,
    ) -> impl FnMut(scene::Size) -> Option<App> {
        let mut mounted = mounted;
        move |viewport| {
            let size = (
                viewport.width.round().max(1.0) as u32,
                viewport.height.round().max(1.0) as u32,
            );
            (size != mounted).then(|| {
                mounted = size;
                build(size.0, size.1)
            })
        }
    }

    /// Writes the AccessKit tree as JSON to `path` (SOUL §7.1 `--dump-a11y`). This
    /// is fully implemented — the semantic ground truth for the agent loop (§6.5).
    pub fn dump_a11y(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let json = schnellui::a11y::dump_json(&self.scene);
        std::fs::write(path, json)
    }

    /// Returns the AccessKit tree as a JSON string without touching the filesystem.
    pub fn a11y_json(&self) -> String {
        schnellui::a11y::dump_json(&self.scene)
    }

    /// Dispatches an inbound AccessKit action to the same handler pointer input
    /// would fire (SOUL §6.3, §7.5 drive step). Returns `true` if a target handler
    /// was found and run.
    pub fn dispatch_action(&mut self, request: &accesskit_action::ActionRequest) -> bool {
        use accesskit_action::{Action, ActionData};
        // Reverse-map the AccessKit target id → WidgetId (SOUL §6.2: the a11y NodeId
        // *is* the WidgetId), verify liveness in the scene, then fire the widget's
        // stored handler through the *same* inbound path a pointer/wheel event takes
        // (SOUL §6.3 — assistive and pointer input converge on one code path). The
        // action selects which handler: `Click` → the click path; `ScrollUp`/
        // `ScrollDown` → one notch of scroll (SOUL §3.2); `Focus`/`Blur` → the
        // keyboard-focus path; `SetValue` → the text-edit path; any other action
        // keeps the click behavior.
        // A scroll action moves the viewport as a key does: from where a reveal
        // still waiting for the next frame puts it, by the window's geometry now.
        // A reveal it asks for would replace one still waiting, so that one
        // runs first.
        if matches!(
            request.action,
            Action::ScrollUp | Action::ScrollDown | Action::ScrollIntoView
        ) {
            self.settle_before_scroll();
        }
        let Some(id) = schnellui::a11y::route_action(&self.scene, request) else {
            return false;
        };
        // Assistive actions obey the same modal boundary as pointer and keyboard
        // input; obscured controls cannot be activated behind a dialog.
        if let Some(panel) = schnellui::widgets::active_modal_panel(&self.scene) {
            if !schnellui::widgets::is_in_subtree(&self.scene, id, panel)
                && !schnellui::widgets::in_spotlight(&self.scene, id)
            {
                return false;
            }
        }
        // Assistive activation/scroll on a modeless background window mirrors a
        // pointer press: raise its shared dialog layer before routing the input.
        // Focus uses `self.focus` below, which performs the same raise once.
        let raised = (request.action != Action::Focus)
            && schnellui::widgets::foreground_dialog_for_widget(&mut self.scene, id);
        let dismissed = if matches!(request.action, Action::Focus | Action::Blur) {
            false
        } else {
            schnellui::widgets::dismiss_open_dropdowns(&self.widgets, &mut self.scene, Some(id))
        };
        let changed = match request.action {
            Action::ScrollUp => schnellui::widgets::dispatch_scroll(
                &self.widgets,
                &mut self.scene,
                id,
                -SCROLL_STEP,
            ),
            Action::ScrollDown => {
                schnellui::widgets::dispatch_scroll(&self.widgets, &mut self.scene, id, SCROLL_STEP)
            }
            // Shows the node where it is, as the platform asked: no focus, no
            // activation.
            Action::ScrollIntoView if self.layout_pending() => {
                schnellui::widgets::request_reveal(&self.widgets, id);
                false
            }
            Action::ScrollIntoView => schnellui::widgets::reveal_widget(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                id,
            ),
            Action::Focus => self.focus(Some(id)),
            Action::Blur => self.focus(None),
            // Increment/Decrement adjust a slider by one step — the same
            // dispatch the keyboard arrows reach (SOUL §6.3).
            Action::Increment => schnellui::widgets::dispatch_adjust(
                &self.widgets,
                &mut self.scene,
                id,
                widgets::Adjust::Steps(1),
            ),
            Action::Decrement => schnellui::widgets::dispatch_adjust(
                &self.widgets,
                &mut self.scene,
                id,
                widgets::Adjust::Steps(-1),
            ),
            Action::SetValue => match &request.data {
                Some(ActionData::Value(v))
                    if self.scene.node(id).map(|n| n.kind) == Some(WidgetKind::Slider) =>
                {
                    v.parse::<f32>().ok().is_some_and(|value| {
                        schnellui::widgets::dispatch_set_slider_value(
                            &self.widgets,
                            &mut self.scene,
                            id,
                            value,
                        )
                    })
                }
                Some(ActionData::Value(v)) => self.set_text_value(id, v),
                _ => false,
            },
            Action::ShowContextMenu => {
                let anchor = self.context_menu_anchor(id);
                self.open_context_menu_anchored(id, anchor, true)
            }
            Action::Click
                if schnellui::widgets::context_menu_trigger_source(&self.widgets, id).is_some() =>
            {
                let source = schnellui::widgets::context_menu_trigger_source(&self.widgets, id)
                    .expect("checked above");
                let anchor = self.context_menu_anchor(source);
                self.open_context_menu_anchored(source, anchor, true)
            }
            Action::Click
                if schnellui::widgets::context_menu_item(&self.widgets, &self.scene, id) =>
            {
                self.activate_context_menu_item(id).is_some()
            }
            // Activating a text field focuses it for typing, as a pointer
            // click on it does.
            Action::Click
                if matches!(
                    self.scene.node(id).map(|n| n.kind),
                    Some(WidgetKind::TextInput | WidgetKind::TextArea)
                ) =>
            {
                self.focus(Some(id))
            }
            Action::Click => {
                schnellui::widgets::dispatch_click(&self.widgets, &mut self.scene, id)
                    | self.run_pending_submit()
            }
            _ => schnellui::widgets::dispatch_click(&self.widgets, &mut self.scene, id),
        };
        dismissed | raised | changed
    }

    /// Drives a backend-neutral semantic scenario action through the retained
    /// backend's existing AccessKit dispatch path.
    ///
    /// The same [`DriveAction`] slice can be passed to the native HTML renderer's
    /// `render_scenario`, keeping scenario definitions independent of WGPU/DOM.
    pub fn drive_action(&mut self, action: &DriveAction) -> bool {
        use accesskit_action::{Action, ActionData, ActionRequest};
        use accesskit_reexport::TreeId;

        let (target, request_action, data) = match action {
            DriveAction::Click(target) => (target, Action::Click, None),
            DriveAction::SetValue(target, value) => (
                target,
                Action::SetValue,
                Some(ActionData::Value(value.clone().into())),
            ),
            DriveAction::Increment(target) => (target, Action::Increment, None),
            DriveAction::Decrement(target) => (target, Action::Decrement, None),
        };
        let Some(widget) = self.find_widget(target.role, target.name.as_deref()) else {
            return false;
        };
        self.dispatch_action(&ActionRequest {
            action: request_action,
            target_tree: TreeId::ROOT,
            target_node: schnellui::a11y::to_access_id(widget),
            data,
        })
    }
}

/// The renderer behind [`App::render_rgba8`]: the wgpu one, or the CPU one when
/// [`Backend::Cpu`] is chosen or no adapter is usable.
pub(crate) enum HeadlessRenderer {
    Gpu(Box<Renderer>),
    Cpu(Box<SoftRenderer>),
}

impl HeadlessRenderer {
    /// Picks the renderer for `backend` after the `SCHNELLUI_BACKEND` override.
    /// [`Backend::Auto`] without a usable adapter becomes the CPU renderer; an
    /// explicitly requested `Software` adapter that is missing stays an error.
    fn new(width: u32, height: u32, backend: Backend) -> Result<HeadlessRenderer, RendererError> {
        match backend.with_env_override() {
            Backend::Cpu => Ok(HeadlessRenderer::cpu(width, height)),
            backend => match Renderer::try_new(width, height, backend) {
                Ok(r) => Ok(HeadlessRenderer::Gpu(Box::new(r))),
                Err(_) if backend == Backend::Auto => Ok(HeadlessRenderer::cpu(width, height)),
                Err(e) => Err(e),
            },
        }
    }

    fn cpu(width: u32, height: u32) -> HeadlessRenderer {
        HeadlessRenderer::Cpu(Box::new(SoftRenderer::new(width, height)))
    }

    fn resize(&mut self, width: u32, height: u32) {
        match self {
            HeadlessRenderer::Gpu(r) => r.resize(width, height),
            HeadlessRenderer::Cpu(r) => r.resize(width, height),
        }
    }

    fn set_scale(&mut self, scale: f32) {
        match self {
            HeadlessRenderer::Gpu(r) => r.set_scale(scale),
            HeadlessRenderer::Cpu(r) => r.set_scale(scale),
        }
    }

    fn set_clear_color(&mut self, color: Color) {
        match self {
            HeadlessRenderer::Gpu(r) => r.set_clear_color(color),
            HeadlessRenderer::Cpu(r) => r.set_clear_color(color),
        }
    }

    fn render_rgba8(&mut self, scene: &Scene, atlas: &GlyphAtlas) -> Vec<u8> {
        match self {
            HeadlessRenderer::Gpu(r) => r.render_rgba8(scene, atlas),
            HeadlessRenderer::Cpu(r) => r.render_rgba8(scene, atlas),
        }
    }

    fn render_to_png(&mut self, scene: &Scene, atlas: &GlyphAtlas) -> Vec<u8> {
        match self {
            HeadlessRenderer::Gpu(r) => r.render_to_png(scene, atlas),
            HeadlessRenderer::Cpu(r) => r.render_to_png(scene, atlas),
        }
    }
}
