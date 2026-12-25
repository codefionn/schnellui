//! App state accessors, subtree replacement and the per-frame pass.

use super::*;

/// Tab stops on either side of a displaced focus that the replacement may
/// hand it to.
const KIN: usize = 6;

impl App {
    /// Sets the logical→physical scale (SOUL §7.1 `--scale`). Affects shaping,
    /// painting, and the PNG's physical dimensions. For a mounted tree, set the scale
    /// via [`App::mount_with_size_scaled`] so build-time glyphs rasterize at the right
    /// physical size; this bare setter suits scenarios with no text (e.g. `Empty`).
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
    }

    /// The logical→physical scale factor (SOUL §7.1).
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Chooses the renderer for headless frames ([`App::render_rgba8`],
    /// [`App::render_to_png`]) and the native window. [`Backend::Auto`] (the
    /// default) draws on the GPU and falls back to the CPU renderer when no wgpu
    /// adapter is usable; [`Backend::Cpu`] never asks for one. The
    /// `SCHNELLUI_BACKEND=cpu|software` environment variable overrides this.
    /// Takes effect for a headless renderer not created yet and for a window not
    /// opened yet.
    pub fn set_backend(&mut self, backend: Backend) {
        self.backend = backend;
    }

    /// The renderer choice set with [`App::set_backend`], before the environment
    /// override.
    pub fn backend(&self) -> Backend {
        self.backend
    }

    /// The glyph atlas the scene's glyph quads sample, for driving a renderer
    /// such as [`SoftRenderer`] directly.
    pub fn glyph_atlas(&self) -> &GlyphAtlas {
        &self.atlas
    }

    /// Sets the smallest logical size the native window may be resized to. Takes effect
    /// when the window is created.
    pub fn set_min_window_size(&mut self, width: f32, height: f32) {
        self.min_window = Some((width, height));
    }

    /// The smallest logical window size set with [`App::set_min_window_size`].
    #[must_use]
    pub fn min_window_size(&self) -> Option<(f32, f32)> {
        self.min_window
    }

    /// Sets the fixed background clear color (SOUL §7.3).
    pub fn set_clear_color(&mut self, color: Color) {
        self.clear = color;
        self.clear_explicit = true;
    }

    /// The fixed background clear color (SOUL §7.3). Read by windowed mode to paint
    /// the surface under the scene with the same background as a headless shot.
    pub fn clear_color(&self) -> Color {
        self.clear
    }

    /// Enables structured JSONL diagnostics for the built-in native window host.
    ///
    /// The trace covers semantic hit paths, focus, cursor selection, raw pointer
    /// capture, drag state, and structural remounts. Configuration is consumed
    /// when a `run_windowed*` method starts. This is a no-op without debug instrumentation.
    pub fn set_interaction_trace(&mut self, trace: InteractionTrace) {
        if crate::LIVE_DEBUG {
            self.interaction_trace = Some(trace);
        }
    }

    /// The logical viewport size.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Resizes the logical viewport and forces a relayout on the next [`App::frame`]
    /// (SOUL §8.1). Used by windowed mode on a window resize.
    ///
    /// **Coarse for now:** this clears `laid_out` so the *whole* tree relayouts on the
    /// next frame, rather than the minimal affected subtree. A window resize is a rare
    /// grow event (the `resize` budget row, SOUL §4.1), so a full re-layout is
    /// acceptable; a finer per-subtree resize path is a future refinement. Ignores a
    /// non-finite or non-positive dimension (keeps the current one).
    pub fn resize(&mut self, width: f32, height: f32) {
        let w = if width.is_finite() && width > 0.0 {
            width
        } else {
            self.size.width
        };
        let h = if height.is_finite() && height > 0.0 {
            height
        } else {
            self.size.height
        };
        let changed = (w, h) != (self.size.width, self.size.height);
        self.size = Size {
            width: w,
            height: h,
        };
        self.laid_out = false;
        // An open menu was placed to fit the old window; a smaller one can
        // leave it hanging past an edge.
        self.refit_context_menu |=
            changed && schnellui::widgets::context_menu_is_open(&self.widgets);
    }

    /// The injected logical clock (SOUL §7.3 — `now == 0`).
    pub fn now(&self) -> u64 {
        self.now
    }

    /// Immutable / mutable access to the retained scene (for tests + scenario setup).
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The root dependency context used to build this application.
    pub fn context(&self) -> &Context {
        &self.context
    }
    pub fn scene_mut(&mut self) -> &mut Scene {
        &mut self.scene
    }

    /// Resolves an application-created component ref in the current mount.
    pub fn resolve_ref(&self, reference: scene::ComponentRef) -> Option<scene::WidgetId> {
        self.scene.resolve_ref(reference)
    }

    /// What every mounted [`Spotlight`](schnellui::widgets::Spotlight) shows now,
    /// in window coordinates. A cold-path read for tests and agents.
    pub fn spotlights(&self) -> Vec<schnellui::widgets::SpotlightInfo> {
        schnellui::widgets::spotlights(&self.widgets)
    }

    /// Rebuilds one referenced branch without reconstructing the surrounding app.
    ///
    /// Widget/layout records owned by the old branch are retired before `view` is
    /// built at the same parent and sibling index. Scroll/edit/focus state outside
    /// the branch, host callbacks, the window and renderer all remain live.
    pub fn replace_subtree(
        &mut self,
        target: scene::ComponentRef,
        view: impl View,
    ) -> Result<scene::WidgetId, MissingSubtreeTarget> {
        self.replace_subtree_boxed(target, Box::new(view))
    }

    /// Applies a type-erased replacement produced for a native or custom host.
    pub fn apply_subtree_replacement(
        &mut self,
        replacement: SubtreeReplacement,
    ) -> Result<scene::WidgetId, MissingSubtreeTarget> {
        let focus_after = replacement.focus_after;
        let ring = replacement.focus_ring || self.handoff_ring();
        let region = self.region_focus_before(replacement.target);
        let root = self.replace_subtree_boxed(replacement.target, replacement.view)?;
        self.note_region_return(
            replacement.target,
            replacement.escape_return,
            replacement.escape_fallback,
            region,
        );
        if let Some(target) = focus_after {
            if let Some(widget) = self.scene.resolve_ref(target) {
                let widget = self.first_focusable_in(widget).unwrap_or(widget);
                let _ = self.focus_after_replacement(widget, ring);
            }
        }
        Ok(root)
    }

    /// Where focus is before the branch of `target` is replaced: the control it lies on when
    /// that is outside the branch (what a docked region returns focus to), or that it lies
    /// inside.
    pub(crate) fn region_focus_before(&self, target: scene::ComponentRef) -> RegionFocus {
        let Some(focused) = self.focused_widget() else {
            return RegionFocus::default();
        };
        let inside = self
            .scene
            .resolve_ref(target)
            .is_some_and(|root| schnellui::widgets::is_in_subtree(&self.scene, focused, root));
        RegionFocus {
            outside: (!inside).then(|| (focused, self.handoff_ring())),
            inside,
        }
    }

    /// Records or forgets what a docked region returns focus to after a replacement. A region
    /// that closes with focus inside it hands focus back to that control.
    pub(crate) fn note_region_return(
        &mut self,
        target: scene::ComponentRef,
        escape_return: bool,
        fallback: Option<scene::ComponentRef>,
        before: RegionFocus,
    ) {
        if !escape_return {
            let entry = self
                .region_returns
                .iter()
                .position(|entry| entry.region == target)
                .map(|index| self.region_returns.remove(index));
            if let Some(entry) = entry.filter(|_| before.inside) {
                if let Some(opener) = entry
                    .opener
                    .filter(|&opener| app_inherit::takes_focus(&self.scene, opener))
                {
                    let _ = self.focus_after_replacement(opener, entry.ring_visible);
                }
            }
            return;
        }
        // A region rebuilt under the keyboard keeps it: focus that fell out goes to the
        // region's first control.
        let root = self.scene.resolve_ref(target).filter(|_| before.inside);
        if let Some(root) = root {
            let kept = self
                .focused_widget()
                .is_some_and(|id| schnellui::widgets::is_in_subtree(&self.scene, id, root));
            if !kept {
                if let Some(first) = self.first_focusable_in(root) {
                    let ring = self.handoff_ring();
                    let _ = self.focus_after_replacement(first, ring);
                }
            }
        }
        if let Some((opener, ring_visible)) = before.outside {
            self.region_returns.retain(|entry| entry.region != target);
            self.region_returns.push(RegionReturn {
                region: target,
                opener: Some(opener),
                ring_visible,
                fallback,
            });
        } else if fallback.is_some() {
            // No opener is known (nothing had focus, or a rebuild kept the old one).
            match self
                .region_returns
                .iter_mut()
                .find(|entry| entry.region == target)
            {
                Some(entry) => entry.fallback = fallback,
                None => self.region_returns.push(RegionReturn {
                    region: target,
                    opener: None,
                    ring_visible: false,
                    fallback,
                }),
            }
        }
    }

    /// The control Escape moves focus to, when focus lies in a docked region.
    pub(crate) fn region_escape_target(&self) -> Option<(scene::WidgetId, bool)> {
        let focused = self.focused_widget()?;
        self.region_returns.iter().rev().find_map(|entry| {
            let root = self.scene.resolve_ref(entry.region)?;
            if !schnellui::widgets::is_in_subtree(&self.scene, focused, root) {
                return None;
            }
            let opener = entry.opener.filter(|&opener| {
                opener != focused && app_inherit::takes_focus(&self.scene, opener)
            });
            // Escape is a key: the keyboard lands on the opener with its ring, whatever
            // opened the region, or the user cannot see where focus went.
            if let Some(opener) = opener {
                return Some((opener, true));
            }
            let fallback = self.scene.resolve_ref(entry.fallback?)?;
            let fallback = self.first_focusable_in(fallback)?;
            (fallback != focused).then_some((fallback, true))
        })
    }

    /// `id` when it takes focus, otherwise its first focusable descendant in
    /// tab order. A reference often lands on a composite's wrapper node, such
    /// as the column around a combo box's field.
    pub(crate) fn first_focusable_in(&self, id: scene::WidgetId) -> Option<scene::WidgetId> {
        a11y::with_tab_order(&self.scene, |order| {
            order
                .iter()
                .copied()
                .find(|&candidate| schnellui::widgets::is_in_subtree(&self.scene, candidate, id))
        })
    }

    /// The focused control's role and name, and how many controls before it
    /// in `nodes` share both: enough to find its counterpart in a rebuilt
    /// branch that gives it no ref. `None` for a control without a name.
    fn likeness_in(
        &self,
        nodes: &[scene::WidgetId],
        focused: scene::WidgetId,
    ) -> Option<(u16, String, usize)> {
        let a11y = self.scene.a11y(focused)?;
        let (role, name) = (a11y.role, a11y.name.clone()?);
        let nth = nodes
            .iter()
            .take_while(|id| **id != focused)
            .filter(|id| {
                self.scene
                    .a11y(**id)
                    .is_some_and(|a| a.role == role && a.name.as_deref() == Some(name.as_str()))
            })
            .count();
        Some((role, name, nth))
    }

    /// Where `id` stands among the nodes of `nodes` with its kind and role:
    /// those values, its index among them and how many there are.
    fn place_in(
        &self,
        nodes: &[scene::WidgetId],
        id: scene::WidgetId,
    ) -> Option<(WidgetKind, u16, usize, usize)> {
        let kind = self.scene.node(id)?.kind;
        let role = self.scene.a11y(id)?.role;
        let peers = || {
            nodes
                .iter()
                .filter(|peer| self.same_place_kind(**peer, kind, role))
        };
        let nth = peers().position(|peer| *peer == id)?;
        Some((kind, role, nth, peers().count()))
    }

    fn same_place_kind(&self, id: scene::WidgetId, kind: WidgetKind, role: u16) -> bool {
        self.scene.node(id).is_some_and(|node| node.kind == kind)
            && self.scene.a11y(id).is_some_and(|a| a.role == role)
    }

    /// Moves the open context menu onto the counterpart, in the branch at
    /// `new_root`, of the control it opened from: by `reference`, else by
    /// `likeness`. A counterpart whose menu has other rows opens it anew once
    /// laid out; none closes the menu.
    fn follow_context_menu(
        &mut self,
        new_root: scene::WidgetId,
        reference: Option<scene::ComponentRef>,
        likeness: Option<(u16, String, usize)>,
    ) {
        let counterpart = self.counterpart_in(new_root, reference, likeness, |app, id| {
            schnellui::widgets::context_menu_source(&app.widgets, &app.scene, id) == Some(id)
        });
        let moved = counterpart.is_some_and(|source| {
            schnellui::widgets::retarget_context_menu(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
                source,
                self.size,
                self.scale,
            )
        });
        if moved {
            return;
        }
        let anchor = schnellui::widgets::open_context_menu_anchor(&self.widgets);
        let opener = schnellui::widgets::context_menu_opener(&self.widgets);
        let row = self.focused_context_menu_row_index();
        let _ = schnellui::widgets::dismiss_context_menu(&self.widgets, &mut self.scene);
        if let (Some(source), Some((_, anchor, can_paste))) = (counterpart, anchor) {
            self.reopen_context_menu = Some(ReopenMenu {
                source,
                anchor,
                can_paste,
                opener,
                row,
            });
        }
    }

    /// The node of the branch at `new_root` that stands for a removed one:
    /// the one with its `reference`, else the one with its role and name,
    /// counted alike. Either must pass `accept`: a reference can sit on a
    /// wrapper around the control.
    fn counterpart_in(
        &self,
        new_root: scene::WidgetId,
        reference: Option<scene::ComponentRef>,
        likeness: Option<(u16, String, usize)>,
        accept: impl Fn(&Self, scene::WidgetId) -> bool,
    ) -> Option<scene::WidgetId> {
        reference
            .and_then(|reference| self.scene.resolve_ref(reference))
            .filter(|id| schnellui::widgets::is_in_subtree(&self.scene, *id, new_root))
            .filter(|id| accept(self, *id))
            .or_else(|| {
                let (role, name, nth) = likeness?;
                self.scene
                    .subtree_nodes(new_root)
                    .into_iter()
                    .filter(|id| {
                        self.scene.a11y(*id).is_some_and(|a| {
                            a.role == role && a.name.as_deref() == Some(name.as_str())
                        })
                    })
                    .nth(nth)
                    .filter(|id| accept(self, *id))
            })
    }

    pub(crate) fn replace_subtree_boxed(
        &mut self,
        target: scene::ComponentRef,
        view: Box<dyn View>,
    ) -> Result<scene::WidgetId, MissingSubtreeTarget> {
        let old_root = self
            .scene
            .resolve_ref(target)
            .ok_or_else(|| structural_update::missing(target))?;
        let removed_nodes = self.scene.subtree_nodes(old_root);
        // Viewports with a restoration key keep their reading position
        // through the swap, as they do across a full remount.
        let keyed_offsets: Vec<(String, f32)> = removed_nodes
            .iter()
            .filter(|id| {
                self.scene
                    .node(**id)
                    .is_some_and(|node| node.kind == WidgetKind::Scroll)
            })
            .filter_map(|id| {
                let key = schnellui::widgets::scroll_restoration_key(&self.widgets, *id)?;
                Some((key, self.scene.scroll_offset(*id).y))
            })
            .collect();
        // End-following viewports keep their pin through a subtree replacement
        // exactly as they do across a full remount (`inherit_scroll_offsets`):
        // record which ones rest at the end of the outgoing content, then
        // re-arm the sentinel after the swap so the next layout clamp lands on
        // the replacement final extent. A viewport the user scrolled away from
        // the end keeps its reading offset untouched.
        // Only a viewport *containing this branch* participates. Re-arming every
        // scene scroll here makes an unrelated header/card replacement jump an
        // otherwise independently-scrolled transcript to its end.
        let mut follow_end_pinned = Vec::new();
        let mut ancestor = Some(old_root);
        while let Some(id) = ancestor {
            if self
                .scene
                .node(id)
                .is_some_and(|node| node.kind == WidgetKind::Scroll)
                && schnellui::widgets::scroll_follows_end(&self.widgets, id)
                && schnellui::widgets::scroll_is_at_end(&self.scene, id)
            {
                follow_end_pinned.push(id);
            }
            ancestor = self.scene.node(id).and_then(|node| node.parent);
        }

        // A replacement is not an outside click, so it must not dismiss open
        // dropdowns. Dismissal fires the host's `on_toggle`, which flips state
        // the host already settled for this replacement: a dropdown closed by
        // its option or an outside press would toggle back open and the next
        // update would rebuild it expanded.
        //
        // An open context menu stays open. One that goes with the branch, in a
        // window of it, closes. One whose control goes moves onto the control's
        // counterpart after the build, found as focus finds it: a slider in it
        // that moved its own control's branch keeps moving.
        // The control that gets focus back when the menu closes moves the same way.
        let identity = |app: &Self, id: scene::WidgetId| {
            removed_nodes.contains(&id).then(|| {
                (
                    app.scene.component_ref(id),
                    app.likeness_in(&removed_nodes, id),
                )
            })
        };
        let menu_follow = match schnellui::widgets::open_context_menu_nodes(&self.widgets) {
            Some((_, root)) if removed_nodes.contains(&root) => {
                let _ = schnellui::widgets::dismiss_context_menu(&self.widgets, &mut self.scene);
                None
            }
            Some((source, _)) => Some((
                identity(self, source),
                schnellui::widgets::context_menu_opener(&self.widgets)
                    .and_then(|opener| identity(self, opener)),
            )),
            None => None,
        };
        // When the focused node goes with the branch, focus should land on the
        // same-identity node of the replacement, else the nearest survivor in
        // the old tab order (next first, then previous), not on nothing.
        let focus_before = self.focused_widget();
        let known: Vec<_> = schnellui::widgets::dialog_panels(&self.widgets)
            .into_iter()
            .filter(|panel| !removed_nodes.contains(panel))
            .collect();
        let mut displaced_focus = None;
        // Nothing focused because the user pressed the body of a window that
        // goes with the branch counts as focus in that window.
        if let Some(focused) = self
            .focused_widget()
            .filter(|focused| removed_nodes.contains(focused))
            .or_else(|| self.pressed_dialog_stand_in(|panel| removed_nodes.contains(&panel)))
        {
            let ring = self.handoff_ring();
            let reference = self.scene.component_ref(focused);
            let likeness = self.likeness_in(&removed_nodes, focused);
            let opener = self
                .modal_opener_of(focused)
                .filter(|id| !removed_nodes.contains(id));
            // A window that goes with the branch takes its neighbours with it:
            // land outside every dialog, not on another window's Close button.
            let home_is_gone =
                schnellui::widgets::enclosing_dialog_panel(&self.widgets, &self.scene, focused)
                    .is_some_and(|panel| removed_nodes.contains(&panel));
            let neighbour = a11y::with_tab_order(&self.scene, |order| {
                let position = order.iter().position(|id| *id == focused)?;
                order[position + 1..]
                    .iter()
                    .map(|id| (*id, true))
                    .chain(order[..position].iter().rev().map(|id| (*id, false)))
                    .filter(|(id, _)| !removed_nodes.contains(id))
                    .find(|(id, _)| {
                        !home_is_gone
                            || schnellui::widgets::enclosing_dialog_panel(
                                &self.widgets,
                                &self.scene,
                                *id,
                            )
                            .is_none()
                    })
            });
            // The controls next to it in the branch, nearest first and the
            // one before ahead of the one after, so a control that removes
            // itself hands focus to the one it belonged with.
            let kin = a11y::with_tab_order(&self.scene, |order| {
                let position = order.iter().position(|id| *id == focused)?;
                let before = order[..position].iter().rev();
                let after = order[position + 1..].iter();
                let near = |ids: &mut dyn Iterator<Item = &scene::WidgetId>| {
                    ids.filter(|id| removed_nodes.contains(id))
                        .take(KIN)
                        .copied()
                        .collect::<Vec<_>>()
                };
                let (before, after) = (near(&mut before.into_iter()), near(&mut after.into_iter()));
                let mut kin = Vec::with_capacity(before.len() + after.len());
                for index in 0..KIN {
                    kin.extend(before.get(index).copied());
                    kin.extend(after.get(index).copied());
                }
                Some(kin)
            })
            .unwrap_or_default()
            .into_iter()
            .filter_map(|id| self.likeness_in(&removed_nodes, id))
            .collect::<Vec<_>>();
            displaced_focus = Some((
                reference,
                likeness,
                kin,
                opener,
                neighbour,
                ring,
                home_is_gone,
            ));
            let previous = self.focused_input_semantics();
            let _ = schnellui::widgets::dispatch_focus(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
                None,
            );
            self.notify_focused_widget_transition(previous);
        }
        // A press or drag held on a control of the branch carries on from the
        // control's counterpart, found as focus finds it, else at the same
        // place among the branch's controls of its kind and role, for a tab
        // whose title changed. A tab clicks on release, so without this a
        // branch rebuilt under the press swallowed the click.
        let held_drag = schnellui::widgets::hold_content_drag(&self.widgets).map(|held| {
            let source = held.source();
            let place = removed_nodes
                .contains(&source)
                .then(|| self.place_in(&removed_nodes, source))
                .flatten();
            (held, identity(self, source), place)
        });
        // So does a pan or fling, on the viewport that takes the offset over.
        let held_touch = schnellui::widgets::touch_scroll(&self.widgets)
            .filter(|touch| removed_nodes.contains(&touch.id))
            .and_then(|touch| {
                let key = schnellui::widgets::scroll_restoration_key(&self.widgets, touch.id)?;
                Some((touch, key))
            });
        schnellui::widgets::purge_nodes(&self.widgets, &mut self.scene, &removed_nodes);
        self.layout.remove_nodes(&removed_nodes);
        let removed = self
            .scene
            .remove_subtree_nodes(old_root, removed_nodes)
            .expect("resolved subtree root must remain live until removal");

        self.paint_bindings.retain_live(&self.scene);
        self.cursor_bindings
            .retain(|binding| self.scene.node(binding.widget).is_some());

        let mut ctx = BuildCtx {
            context: self.context.clone(),
            runtime: self.widgets.clone(),
            scene: &mut self.scene,
            layout: &mut self.layout,
            text: &mut self.text,
            atlas: &mut self.atlas,
            scale: self.scale,
        };
        let new_root = view.build(&mut ctx, removed.parent);
        if let Some(parent) = removed.parent {
            self.scene
                .move_child_to_index(parent, new_root, removed.child_index);
        } else {
            self.scene.set_root(new_root);
        }
        self.scene.set_component_ref(new_root, target);
        self.layout
            .sync_replacement(&self.scene, new_root, removed.parent);
        if !keyed_offsets.is_empty() {
            for id in self.scene.subtree_nodes(new_root) {
                let Some(key) = schnellui::widgets::scroll_restoration_key(&self.widgets, id)
                else {
                    continue;
                };
                if let Some((_, offset)) = keyed_offsets.iter().find(|(k, _)| *k == key) {
                    self.scene
                        .set_scroll_offset(id, Point { x: 0.0, y: *offset });
                }
                if let Some((touch, _)) = held_touch.as_ref().filter(|(_, k)| *k == key) {
                    schnellui::widgets::transfer_touch_scroll(&self.widgets, id, *touch);
                }
            }
        }
        for id in follow_end_pinned {
            if self.scene.node(id).is_some() {
                // Clamped onto the replacement real content end by the next
                // layout pass, mirroring the follow_end mount-time sentinel.
                self.scene.set_scroll_offset(
                    id,
                    Point {
                        x: 0.0,
                        y: f32::MAX,
                    },
                );
            }
        }
        self.scene
            .mark_dirty(removed.parent.unwrap_or(new_root), scene::DirtyFlags::ALL);
        if let Some((source, opener)) = menu_follow {
            if let Some((reference, likeness)) = opener {
                let focusable = |app: &Self, id: scene::WidgetId| {
                    app.scene.a11y(id).is_some_and(|a| {
                        a11y::ActionFlags(a.actions).contains(a11y::ActionFlags::FOCUS)
                    })
                };
                if let Some(opener) = self.counterpart_in(new_root, reference, likeness, focusable)
                {
                    schnellui::widgets::set_context_menu_opener(&self.widgets, opener);
                }
            }
            if let Some((reference, likeness)) = source {
                self.follow_context_menu(new_root, reference, likeness);
            }
        }
        if let Some((held, identity, place)) = held_drag {
            let drag_source = |app: &Self, id: scene::WidgetId| {
                schnellui::widgets::is_content_drag_source(&app.widgets, id)
            };
            let source = match identity {
                None => Some(held.source()).filter(|id| self.scene.node(*id).is_some()),
                Some((reference, likeness)) => self
                    .counterpart_in(new_root, reference, likeness, drag_source)
                    .or_else(|| {
                        let (kind, role, nth, count) = place?;
                        let peers: Vec<_> = self
                            .scene
                            .subtree_nodes(new_root)
                            .into_iter()
                            .filter(|id| self.same_place_kind(*id, kind, role))
                            .collect();
                        (peers.len() == count)
                            .then(|| peers[nth])
                            .filter(|id| drag_source(self, *id))
                    }),
            };
            if let Some(source) = source {
                if let Some(point) = schnellui::widgets::resume_content_drag(
                    &self.widgets,
                    &mut self.scene,
                    held,
                    source,
                ) {
                    self.redrive_content_drag = Some(point);
                }
            }
        }
        self.note_opened_modal(focus_before, &known);
        if let Some((reference, likeness, kin, opener, neighbour, ring, home_is_gone)) =
            displaced_focus
        {
            let new_nodes = self.scene.subtree_nodes(new_root);
            let alike = |(role, name, nth): &(u16, String, usize)| {
                new_nodes
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.scene.a11y(*id).is_some_and(|a| {
                            a.role == *role && a.name.as_deref() == Some(name.as_str())
                        })
                    })
                    .nth(*nth)
            };
            let focusable = |id: &scene::WidgetId| {
                self.scene.a11y(*id).is_some_and(|a| {
                    a11y::ActionFlags(a.actions).contains(a11y::ActionFlags::FOCUS)
                })
            };
            // The same control: by its ref, else the one in the new branch
            // with the focused one's role and name, counted alike.
            let same_identity = reference
                .and_then(|reference| self.scene.resolve_ref(reference))
                .or_else(|| likeness.as_ref().and_then(alike))
                .filter(|id| schnellui::widgets::is_in_subtree(&self.scene, *id, new_root))
                .filter(|id| {
                    self.scene.a11y(*id).is_some_and(|a| {
                        a11y::ActionFlags(a.actions).contains(a11y::ActionFlags::FOCUS)
                    })
                });
            // Focus lost with the branch, and the branch opened a window:
            // it goes into the window, as dialog.show() does, before any
            // neighbour. The same control, or the opener a closed window
            // returns to, still comes first.
            //
            // A neighbour is only a hand-off for a visible (keyboard) focus.
            // Invisible pointer focus is cleared instead, and the neighbour
            // becomes the starting point of the next Tab.
            let mut parked = None;
            let new_window = self.first_control_of_new_window(&known);
            // A window with no opener: the front window left open gives focus to its
            // control, else the page's first tab stop.
            let closed_fallback = home_is_gone
                .then(|| {
                    let windows =
                        schnellui::widgets::dialogs_front_first(&self.widgets, &self.scene);
                    self.closed_window_fallback(&windows)
                })
                .flatten();
            // A control that went away with no counterpart: its nearest
            // neighbour that the new branch still has. It comes before a
            // rebuilt window's first control and any survivor outside the
            // branch, so a keyboard user stays where they were.
            let kin = kin
                .iter()
                .filter_map(alike)
                .find(|id| focusable(id) && app_inherit::takes_focus(&self.scene, *id));
            let (heir, ring) = match (same_identity, opener) {
                (Some(id), _) => (Some(id), ring),
                // The ring follows how the window closed, not how it opened.
                (None, Some(id)) => (Some(id), self.keyboard_modality),
                (None, None) if ring && kin.is_some() => (kin, ring),
                (None, None) if new_window.is_none() && closed_fallback.is_some() => {
                    (closed_fallback, self.keyboard_modality)
                }
                (None, None) => (
                    new_window.or_else(|| {
                        let (id, after) = kin.map(|id| (id, true)).or_else(|| {
                            neighbour.filter(|(id, _)| self.scene.node(*id).is_some())
                        })?;
                        if ring {
                            Some(id)
                        } else {
                            parked = Some(schnellui::widgets::NavStart {
                                widget: id,
                                before: after,
                            });
                            None
                        }
                    }),
                    ring,
                ),
            };
            if let Some(start) = parked.filter(|start| {
                app_inherit::takes_focus(&self.scene, start.widget)
                    && self.first_control_of_new_window(&known).is_none()
            }) {
                schnellui::widgets::set_nav_start(&self.widgets, Some(start));
            }
            let heir = heir
                .filter(|heir| app_inherit::takes_focus(&self.scene, *heir))
                .or_else(|| self.first_control_of_new_window(&known));
            let blocked = heir.is_none_or(|heir| {
                schnellui::widgets::active_modal_panel(&self.scene).is_some_and(|panel| {
                    !schnellui::widgets::is_in_subtree(&self.scene, heir, panel)
                })
            });
            if let (Some(heir), false) = (heir, blocked) {
                let _ = self.focus_after_replacement(heir, ring);
            }
        }
        Ok(new_root)
    }

    /// Layout passes run since mount. A diagnostic for tests and tooling: a pass
    /// that repeats without a new layout request shows up here.
    pub fn layout_runs(&self) -> u64 {
        self.layout_runs
    }

    /// Runs one synchronous frame: **pull → layout → paint → a11y**, each pass
    /// walked only over its dirty subtree (SOUL §8.1). No event loop (SOUL §7.1).
    pub fn frame(&mut self) {
        let _ = self.settle_frame();
        self.scene.clear_dirty();
    }

    /// Pins the clock read by theme transitions, loading spinners and trailing
    /// scroll callbacks. `None` returns to the wall clock. Simulations pin it so
    /// a run depends only on its inputs and the time steps it chooses.
    pub fn set_clock(&mut self, now: Option<Instant>) {
        schnellui::widgets::set_clock(&self.widgets, now);
    }

    /// The current app time: the pinned clock, else the wall clock.
    pub fn clock_now(&self) -> Instant {
        schnellui::widgets::now(&self.widgets)
    }

    /// Runs the native host's redraw at a pinned time `now`: due trailing scroll
    /// callbacks fire, an active theme transition advances, then one [`App::frame`]
    /// settles everything else. The clock stays pinned at `now` afterwards.
    pub fn frame_at(&mut self, now: Instant) {
        self.set_clock(Some(now));
        let _ = schnellui::widgets::fire_due_scroll_callbacks(&self.widgets, now);
        let _ = self.advance_theme_transition();
        self.frame();
    }

    /// Whether the app needs another frame without new input: an animation is
    /// running, an SVG raster is in flight, edge auto-scroll is held, or the app
    /// asked for continuous redraw. Native hosts pace redraws on this.
    pub fn wants_animation_frame(&self) -> bool {
        schnellui::widgets::pending_svg_rasters(&self.widgets) > 0
            || self.continuous_redraw
            || (self.animations_enabled
                && schnellui::widgets::has_loading_spinners(&self.widgets, &self.scene))
            || (self.animations_enabled
                && schnellui::widgets::has_floating_label_animations(&self.widgets))
            || schnellui::widgets::has_active_edge_auto_scroll(&self.widgets, &self.scene)
            || schnellui::widgets::touch_fling_active(&self.widgets)
            || self.theme_transition_active()
    }

    /// Whether input since the last frame changed geometry that has not been
    /// laid out yet, so a hit test now would find widgets where they were.
    pub(crate) fn layout_pending(&self) -> bool {
        !self.laid_out
            || (!self.scene.layout_dirty().is_empty()
                && self.scene.layout_epoch() != self.layout_consumed_epoch)
    }

    /// Runs the frame passes now when a scroll by wheel, keys or an
    /// accessibility action would read what the last frame left. A reveal
    /// waiting for layout (an edit that resized a text area) runs first, so the
    /// scroll moves from where it puts the viewport, as it does when a frame
    /// comes between them; otherwise the reveal runs after it and takes the
    /// scroll back. Geometry a resize or a rebuild changed is laid out, so the
    /// scroll finds the viewport where it is, pages by its height and stops
    /// at the end it has now.
    pub(crate) fn settle_before_scroll(&mut self) {
        if self.layout_pending() || schnellui::widgets::pending_reveal(&self.widgets).is_some() {
            let _ = self.settle_frame();
        }
    }

    /// Runs the frame passes when a reveal still waits for layout (a
    /// composition or an edit that has to show its caret) before a pointer
    /// event reads where things are. The reveal moves the page first, as it
    /// does when a frame comes between them, so a press or a drag finds the
    /// text and the controls where that frame puts them, and the reveal
    /// shows what the input was about, not where the drag ends.
    pub(crate) fn settle_reveal_before_pointer(&mut self) {
        if !self.settling && schnellui::widgets::pending_reveal(&self.widgets).is_some() {
            let _ = self.settle_frame();
        }
    }

    /// Runs the retained passes while keeping the resulting dirty channels alive.
    /// The native host uses this narrow seam to publish AccessKit changes and
    /// present pixels before retiring the frame; headless callers use [`App::frame`].
    pub(crate) fn settle_frame(&mut self) -> bool {
        let outer = std::mem::replace(&mut self.settling, true);
        // A fling moves on content that is laid out, so what a rebuild or a
        // resize changed settles first.
        let unsettled =
            self.layout_pending() && schnellui::widgets::touch_fling_active(&self.widgets);
        let mut changed = self.settle_frame_passes();
        if unsettled {
            changed |= self.settle_frame_passes();
        }
        self.settling = outer;
        changed
    }

    fn settle_frame_passes(&mut self) -> bool {
        use schnellui::widgets::FrameActivity;

        let mut layout_changed = false;
        let mut activity = self.widgets.frame_activity();
        // An opt-in reactive theme binding is a whole-tree structural dependency:
        // poll it before every other pull so a changed design rebuilds first and
        // the remainder of this frame operates exclusively on the replacement.
        // Subscription readiness is delivered by the flush, so settle first.
        // A submit requested through the widget API directly (a host calling
        // `dispatch_click`) runs before anything else reads the tree.
        if activity.has(FrameActivity::PENDING_SUBMIT) {
            let _ = self.run_pending_submit();
            activity = self.widgets.frame_activity();
        }
        schnellui::signal::Runtime::flush();
        if self.theme_binding.is_some() {
            self.poll_theme_binding();
            activity = self.widgets.frame_activity();
        }
        if self.hot_reload.is_some() {
            self.poll_hot_reload();
            activity = self.widgets.frame_activity();
        }
        // ---- PULL: settle the signal graph, then the widgets-side dynamic slots.
        // Runtime::flush drains queued effects/subscriptions (SOUL §3.1).
        // run_dynamic_slots re-runs only ready producers, and on a *changed* value
        // mutates the retained node in place — updating a11y (name/value) + paint and
        // flagging exactly the channels it touched (PAINT + A11Y, plus LAYOUT if the
        // measured width moved). Work is proportional to affected dynamic sites
        // (Directive #4), not all registered sites or the tree size.
        schnellui::signal::Runtime::flush();
        // Reactive paint bindings (the zero-alloc rerender_1_signal path): evaluate
        // each `|| -> Color` and write it to its node. `set_color` compares before
        // writing, so an unchanged colour stays clean; a changed one flags PAINT and
        // folds the node's rect into `scene.paint_dirty()` — no relayout, no allocation.
        let pre_paint_dirty_len = self.scene.paint_dirty().len();
        self.paint_bindings.run(&mut self.scene);
        let post_paint_bindings_epoch = self.scene.paint_epoch();
        if activity.has(FrameActivity::REACTIVE_ATTRS) {
            schnellui::widgets::run_reactive_attributes(
                &self.widgets,
                &mut self.scene,
                &mut self.layout,
                &mut self.text,
                &mut self.atlas,
            );
            activity = self.widgets.frame_activity();
        }
        if activity.has(FrameActivity::DYNAMIC_SLOTS | FrameActivity::TERMINAL_GRIDS) {
            schnellui::widgets::run_dynamic_slots(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
            );
        }
        if activity.has(FrameActivity::DROPDOWN_RELABELS) {
            schnellui::widgets::relabel_dropdown_triggers(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
            );
        }
        if activity.has(FrameActivity::DYNAMIC_IMAGES) {
            schnellui::widgets::poll_dynamic_images(&self.widgets, &mut self.scene);
        }
        // Pointer-edge scrolling is an input-driven animation. It remains active
        // under reduced-motion preferences because it directly tracks a held
        // pointer rather than adding decorative motion.
        if activity.has(FrameActivity::EDGE_AUTO_SCROLL) {
            schnellui::widgets::tick_edge_auto_scroll(&self.widgets, &mut self.scene);
        }
        // So does a fling: it is where the finger's flick sends the content.
        if activity.has(FrameActivity::TOUCH_FLING) && !self.layout_pending() {
            schnellui::widgets::tick_touch_fling(&self.widgets, &mut self.scene);
        }
        // Continuously animated indicators and short input-label transitions mutate
        // retained fragments in place. Trees without either pay only sparse-map
        // emptiness checks and remain purely reactive.
        if activity.has(FrameActivity::SPINNERS | FrameActivity::FLOATING_LABELS) {
            if self.animations_enabled {
                if activity.has(FrameActivity::SPINNERS) {
                    schnellui::widgets::tick_loading_spinners(&self.widgets, &mut self.scene);
                }
                if activity.has(FrameActivity::FLOATING_LABELS) {
                    schnellui::widgets::tick_floating_labels(
                        &self.widgets,
                        &mut self.scene,
                        &mut self.text,
                        &mut self.atlas,
                    );
                }
            } else {
                if activity.has(FrameActivity::SPINNERS) {
                    schnellui::widgets::pause_loading_spinners(&self.widgets);
                }
                // Reduced motion keeps the state change but removes its interpolation.
                if activity.has(FrameActivity::FLOATING_LABELS) {
                    schnellui::widgets::finish_floating_label_animations(
                        &self.widgets,
                        &mut self.scene,
                        &mut self.text,
                        &mut self.atlas,
                    );
                }
            }
        }
        // Pull in any finished async SVG rasterizations (SOUL §8.1 image pipeline):
        // each landing writes its reserved atlas rect (revision bump ⇒ the renderer
        // re-uploads) and flags the widget paint-dirty. Non-blocking; with nothing
        // in flight this is a single counter check — no lock, no allocation.
        if activity.has(FrameActivity::SVG_PENDING) {
            schnellui::widgets::drain_svg_rasters(&self.widgets, &mut self.scene);
        }

        // ---- LAYOUT (if layout-dirty): recompute geometry, then anchor paint to it.
        // A virtual list is the one retained view that needs a bounded feedback
        // loop: it reconciles its keyed pixel window before layout, then observes
        // actual variable row heights afterwards. At most two follow-up passes
        // absorb an initial viewport and changed estimates; clean frames still do
        // no list work and take the ordinary single-pass path.
        // A spotlight layer is as big as the window, whatever the root content is.
        if activity.has(FrameActivity::SPOTLIGHTS)
            && schnellui::widgets::fit_spotlight_layers(&self.widgets, &mut self.layout, self.size)
        {
            self.laid_out = false;
        }
        let has_virtual_lists = activity.has(FrameActivity::VIRTUAL_LISTS);
        let mut check_row_refocus = activity.has(FrameActivity::ROW_REFOCUS);
        for _ in 0..3 {
            let virtual_changed = if has_virtual_lists {
                check_row_refocus = true;
                schnellui::widgets::reconcile_virtual_lists(
                    &self.widgets,
                    &self.context,
                    &mut self.scene,
                    &mut self.layout,
                    &mut self.text,
                    &mut self.atlas,
                    self.scale,
                )
            } else {
                false
            };
            // A row rebuilt in place keeps the keyboard where it was: on the same control
            // of the new row.
            if check_row_refocus {
                if let Some((heir, ring)) = schnellui::widgets::take_row_refocus(&self.widgets) {
                    let kept = schnellui::widgets::take_row_refocus_kept(&self.widgets);
                    if self.scene.node(heir).is_some() {
                        if kept {
                            let _ = self.restore_focus_after_remount(RemountFocus {
                                target: heir,
                                ring_visible: ring,
                            });
                        } else {
                            let _ = self.focus_after_replacement(heir, ring);
                        }
                    }
                }
            }
            let Some(root) = self.scene.root() else { break };
            let layout_requested = !self.scene.layout_dirty().is_empty()
                && self.scene.layout_epoch() != self.layout_consumed_epoch;
            let needs_layout = virtual_changed || !self.laid_out || layout_requested;
            if !needs_layout {
                break;
            }
            // Structural mounts synchronize once. Later style/text dirtiness
            // reuses the resident Taffy graph; virtual rows refresh only their
            // list parent and newly entering row branches.
            if !self.laid_out {
                self.layout.sync_tree(&self.scene, root);
            } else {
                self.layout
                    .sync_dirty_nodes(&self.scene, self.scene.layout_dirty());
            }
            let text = &mut self.text;
            let widgets = &self.widgets;
            self.layout
                .compute_with(&mut self.scene, root, self.size, &mut |id, avail| {
                    schnellui::widgets::measure_text(widgets, id, avail, text)
                });
            self.layout_consumed_epoch = self.scene.layout_epoch();
            self.layout_runs += 1;
            schnellui::widgets::clamp_scroll_offsets(&self.widgets, &mut self.scene);
            self.scene.keep_tops_in_view();
            schnellui::widgets::emit_wrapped_paint(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
            );
            schnellui::widgets::fit_text_fields(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
            );
            schnellui::widgets::set_window_size(&self.widgets, self.size);
            schnellui::widgets::reposition_paint(&self.widgets, &mut self.scene);
            self.laid_out = true;
            layout_changed = true;
            if !has_virtual_lists
                || !schnellui::widgets::measure_virtual_lists(
                    &self.widgets,
                    &mut self.scene,
                    &mut self.layout,
                )
            {
                break;
            }
        }

        // A focus or an edit that waited for layout scrolls its viewports now.
        if self.laid_out && (layout_changed || activity.has(FrameActivity::PENDING_REVEAL)) {
            schnellui::widgets::flush_pending_reveal(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
            );
        }

        // Layout slides paint to new origins but never resizes a hover wash or
        // focus ring that was sized before it; lay those again where the
        // decorated paint changed size.
        if self.refit_context_menu && self.laid_out {
            self.refit_context_menu = false;
            if let Some((source, _, _)) =
                schnellui::widgets::open_context_menu_anchor(&self.widgets)
            {
                // The same rows, laid out again for the new window, so the
                // keyboard's row and hover stay; a menu that cannot be laid
                // out again closes.
                let ok = schnellui::widgets::retarget_context_menu(
                    &self.widgets,
                    &mut self.scene,
                    &mut self.text,
                    &mut self.atlas,
                    source,
                    self.size,
                    self.scale,
                );
                if !ok {
                    let _ = self.dismiss_context_menu();
                }
            }
        }
        if let Some(menu) = self.reopen_context_menu.take_if(|_| self.laid_out) {
            self.reopen_menu(menu);
        }
        if let Some(point) = self.redrive_content_drag.take_if(|_| self.laid_out) {
            let _ = self.update_drag(point);
        }
        if layout_changed {
            // Layout moved content under a pointer at rest (a resize, a theme
            // with other sizes, rows mounted or added): hover goes to what is
            // under it now without waiting for the pointer to move, as a browser
            // recomputes :hover after a layout change. Tooltips only follow
            // their control; none appears (see `refresh_resting_hover`).
            let _ = self.refresh_resting_hover();
            schnellui::widgets::relay_moved_decorations(&self.widgets, &mut self.scene);
        }

        // PTY output ordinarily changes pixels without changing terminal grid
        // dimensions. Emit that retained paint on every settled frame; the widget
        // skips clean grids, while changed grids no longer wait for an unrelated
        // layout or pointer event before their primitives reach the renderer.
        if activity.has(FrameActivity::TERMINAL_GRIDS) {
            schnellui::widgets::emit_terminal_grid_paint(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
            );
        }
        // Scrolling never relayouts, so text areas in a Scroll re-emit their
        // visible row band here when the offset leaves it.
        if activity.has(FrameActivity::TEXT_AREAS) {
            schnellui::widgets::emit_scrolled_text_areas(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
            );
        }

        // Spotlights follow their targets: after layout, scroll offsets and the
        // widget repaints above, so the hole is where the target is drawn.
        if activity.has(FrameActivity::SPOTLIGHTS)
            && schnellui::widgets::update_spotlights(&self.widgets, &mut self.scene, &mut self.text)
        {
            // A callout placed just now moved under a resting pointer too, so
            // hover goes to what is under it after the move, and a ring or
            // wash on a control inside it is laid for where it now is.
            let _ = self.refresh_resting_hover();
            schnellui::widgets::relay_moved_decorations(&self.widgets, &mut self.scene);
        }

        // Widget repaints above re-emit primitives in theme colours; put bound
        // colours back on the repainted nodes (no closure calls) before the
        // dirty channels are consumed.
        if activity.has(FrameActivity::REACTIVE_COLORS) {
            schnellui::widgets::reapply_reactive_colors(&self.widgets, &mut self.scene);
        }
        if pre_paint_dirty_len > 0 || self.scene.paint_epoch() != post_paint_bindings_epoch {
            self.paint_bindings.reapply(&mut self.scene);
        }

        layout_changed
    }

    /// Builds an incremental AccessKit [`TreeUpdate`](accesskit_reexport::TreeUpdate)
    /// for the nodes currently in the a11y-dirty set (SOUL §6.2) — the payload a
    /// platform adapter would push after a frame. Foreign AccessKit types own their
    /// storage, so this allocates proportionally to the changed nodes (the budgeted
    /// a11y row, §6.2 — never the literal-zero paint path). Call it *before*
    /// [`App::frame`] clears the dirty set, or right after a mutation.
    pub fn a11y_tree_update(&self) -> accesskit_reexport::TreeUpdate {
        schnellui::a11y::build_incremental_tree_update(&self.scene)
    }

    /// Registers a reactive **paint binding**: `eval` runs under a tracked
    /// subscription on the next [`App::frame`] and again only on frames after a
    /// signal it read changed (a clean frame calls no binding). Its `Color` is
    /// written to `node` via `scene.set_color` (SOUL §1 — a signal changing
    /// repaints one node). State that is not a signal never re-runs `eval`. `eval`
    /// should read `Copy` signal values
    /// and return a `Copy` `Color` so the steady-state frame stays literal-zero
    /// (SOUL §4.1). This is the non-text sibling of the widgets' dynamic-text slots.
    pub fn bind_paint(&mut self, node: WidgetId, eval: impl FnMut() -> Color + 'static) {
        self.paint_bindings.push(node, Box::new(eval));
    }

    /// Locates the first widget carrying `role` and (if `name` is `Some`) that
    /// accessible name, in tree pre-order (SOUL §7.5 — locate by semantics, never by
    /// pixel coordinates). The seam a drive script uses to aim an `ActionRequest`.
    pub fn find_widget(&self, role: a11y::Role, name: Option<&str>) -> Option<scene::WidgetId> {
        let target = role.as_u16();
        fn walk(
            scene: &Scene,
            id: scene::WidgetId,
            target: u16,
            name: Option<&str>,
        ) -> Option<scene::WidgetId> {
            if !scene.is_visible(id) {
                return None;
            }
            if let Some(a) = scene.a11y(id) {
                if a.role == target && name.map(|n| a.name.as_deref() == Some(n)).unwrap_or(true) {
                    return Some(id);
                }
            }
            if let Some(node) = scene.node(id) {
                for &c in &node.children {
                    if let Some(found) = walk(scene, c, target, name) {
                        return Some(found);
                    }
                }
            }
            None
        }
        self.scene
            .root()
            .and_then(|r| walk(&self.scene, r, target, name))
    }
}
