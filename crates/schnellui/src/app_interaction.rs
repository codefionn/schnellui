use super::*;

impl App {
    /// Moves keyboard focus to `target` (or clears it with `None`) — the same
    /// exclusive [`StateFlags::FOCUSED`](a11y::StateFlags::FOCUSED) path an inbound
    /// AccessKit `Focus`/`Blur` action and the windowed Tab/click take (SOUL §6.3).
    /// An open dropdown outside `target` is dismissed, and so is an open
    /// context menu unless `target` is one of its rows. Returns `true` if
    /// focus actually moved (⇒ redraw).
    pub fn focus(&mut self, target: Option<scene::WidgetId>) -> bool {
        self.focus_with(target, true)
    }

    /// [`Self::focus`] with the dismissal of open dropdowns on or off. Focus
    /// continuity across a structural change runs it off: a replacement is
    /// not an outside click, and dismissing there fires the host's
    /// `on_toggle`, which flips state the host already settled for that change
    /// (see `App::replace_subtree_boxed`). A context menu has no such callback
    /// and is dismissed either way.
    fn focus_with(&mut self, target: Option<scene::WidgetId>, dismiss_dropdowns: bool) -> bool {
        // An edit or a focus before this one may still wait for layout to show
        // its control. It shows it first, as it does when a frame comes
        // between them, rather than giving way to the reveal this focus asks
        // for, and before leaving the control takes back its composition.
        if !self.settling
            && schnellui::widgets::pending_reveal(&self.widgets).is_some_and(|p| Some(p) != target)
        {
            let _ = self.settle_frame();
        }
        self.keyboard_modality = true;
        let previous = self.focused_input_semantics();
        let dismissed = dismiss_dropdowns
            && schnellui::widgets::dismiss_open_dropdowns(&self.widgets, &mut self.scene, target);
        // Focus walking the rows of an open menu keeps it open.
        let context_dismissed =
            !target.is_some_and(|id| {
                schnellui::widgets::context_menu_item(&self.widgets, &self.scene, id)
            }) && schnellui::widgets::dismiss_context_menu(&self.widgets, &mut self.scene);
        let raised = target
            .filter(|id| {
                schnellui::widgets::active_modal_panel(&self.scene)
                    .map(|panel| {
                        schnellui::widgets::is_in_subtree(&self.scene, *id, panel)
                            || schnellui::widgets::in_spotlight(&self.scene, *id)
                    })
                    .unwrap_or(true)
            })
            .map(|id| schnellui::widgets::foreground_dialog_for_widget(&mut self.scene, id))
            .unwrap_or(false);
        let changed = dismissed
            | context_dismissed
            | raised
            | schnellui::widgets::dispatch_focus(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
                target,
            );
        self.notify_focused_widget_transition(previous);
        // Keyboard, assistive and programmatic focus scroll the control into
        // view; a pointer press (below) does not, the target is under the
        // pointer already. Before a layout has run the rect would be stale, so
        // the reveal then waits for it.
        let revealed = target
            .filter(|id| self.focused_widget() == Some(*id))
            .is_some_and(|id| self.reveal_focused(id));
        changed | revealed
    }

    /// Scrolls the enclosing viewports of the focused `id` to show it, now when
    /// the layout is current and else right after the next layout pass.
    fn reveal_focused(&mut self, id: scene::WidgetId) -> bool {
        if self.layout_pending() {
            schnellui::widgets::request_reveal(&self.widgets, id);
            return false;
        }
        let scrolled =
            schnellui::widgets::reveal_widget(&self.widgets, &mut self.scene, &mut self.text, id);
        // A virtual list builds the rows the scroll brought into its window
        // on the next layout, and rows it had only estimated can come out
        // taller. The reveal runs again once they are measured.
        if scrolled
            && self
                .widgets
                .frame_activity()
                .has(schnellui::widgets::FrameActivity::VIRTUAL_LISTS)
        {
            schnellui::widgets::request_reveal(&self.widgets, id);
        }
        scrolled
    }

    /// Activates the modeless window under a pointer press the way a desktop
    /// does: it comes to the front and takes keyboard focus, restoring the
    /// control that last had focus in it, else leaving nothing focused. Focus
    /// stays out of the window behind it, and the ring stays hidden since this
    /// is pointer focus. A press in the window that already holds focus, in a
    /// modal or outside every window changes nothing. Returns whether a window
    /// was activated.
    pub(crate) fn activate_window_at(&mut self, hit: Option<scene::WidgetId>) -> bool {
        self.keyboard_modality = false;
        self.pressed_dialog = hit.and_then(|hit| {
            schnellui::widgets::pressed_dialog_panel(&self.widgets, &self.scene, hit)
        });
        let Some((layer, remembered)) = hit.and_then(|hit| {
            schnellui::widgets::window_to_activate(&self.widgets, &self.scene, hit)
        }) else {
            return false;
        };
        schnellui::widgets::foreground_dialog_for_widget(&mut self.scene, layer);
        self.pointer_focus(remembered);
        true
    }

    /// The control a pointer press on `hit` can focus: `hit` or its nearest
    /// focusable ancestor.
    pub(crate) fn pointer_focus_target(
        &self,
        hit: Option<scene::WidgetId>,
    ) -> Option<scene::WidgetId> {
        let mut current = hit;
        while let Some(id) = current {
            if self
                .scene
                .a11y(id)
                .is_some_and(|a| a11y::ActionFlags(a.actions).contains(a11y::ActionFlags::FOCUS))
            {
                return Some(id);
            }
            current = self.scene.node(id).and_then(|node| node.parent);
        }
        None
    }

    /// Moves focus from a pointer press. This preserves the semantic focus used
    /// by keyboard dispatch and AccessKit while matching native HTML
    /// `:focus-visible`: ordinary pointer-focused controls do not wear the
    /// keyboard ring. Text editables do wear it and also paint their focused
    /// border and caret, matching browser keyboard-input heuristics.
    pub fn pointer_focus(&mut self, target: Option<scene::WidgetId>) -> bool {
        self.keyboard_modality = false;
        let previous = self.focused_input_semantics();
        let target = self.pointer_focus_target(target);
        let dismissed =
            schnellui::widgets::dismiss_open_dropdowns(&self.widgets, &mut self.scene, target);
        // Focus walking the rows of an open menu keeps it open.
        let context_dismissed =
            !target.is_some_and(|id| {
                schnellui::widgets::context_menu_item(&self.widgets, &self.scene, id)
            }) && schnellui::widgets::dismiss_context_menu(&self.widgets, &mut self.scene);
        let raised = target
            .filter(|id| {
                schnellui::widgets::active_modal_panel(&self.scene)
                    .map(|panel| {
                        schnellui::widgets::is_in_subtree(&self.scene, *id, panel)
                            || schnellui::widgets::in_spotlight(&self.scene, *id)
                    })
                    .unwrap_or(true)
            })
            .map(|id| schnellui::widgets::foreground_dialog_for_widget(&mut self.scene, id))
            .unwrap_or(false);
        let changed = dismissed
            | context_dismissed
            | raised
            | schnellui::widgets::dispatch_pointer_focus(
                &self.widgets,
                &mut self.scene,
                &mut self.text,
                &mut self.atlas,
                target,
            );
        self.notify_focused_widget_transition(previous);
        changed
    }

    pub(crate) fn notify_focused_widget_transition(
        &mut self,
        previous: Option<(u16, Option<String>)>,
    ) {
        // A window gives focus back to this control when it is activated.
        if let Some(focused) = self.focused_widget() {
            schnellui::widgets::remember_dialog_focus(&self.widgets, &self.scene, focused);
        }
        let current = self.focused_input_semantics();
        if previous == current {
            return;
        }
        if let Some((role, name)) = previous {
            let _ = self.dispatch_focused_input_to(
                role,
                name.as_deref(),
                FocusedInputEvent::Focus(RawFocusEvent::WidgetLost),
            );
        }
        if let Some((role, name)) = current {
            let _ = self.dispatch_focused_input_to(
                role,
                name.as_deref(),
                FocusedInputEvent::Focus(RawFocusEvent::WidgetGained),
            );
        }
    }

    /// Restores focus after replacing the retained tree without treating that
    /// restoration as a new interaction. In particular, a structural remount
    /// that just opened a dropdown must not immediately dismiss it merely
    /// because the previous tree's focused control is restored elsewhere.
    pub(crate) fn restore_focus_after_remount(&mut self, focus: RemountFocus) -> bool {
        if schnellui::widgets::active_modal_panel(&self.scene).is_some_and(|panel| {
            !schnellui::widgets::is_in_subtree(&self.scene, focus.target, panel)
        }) {
            // A newly opened modal owns focus. Do not resurrect a surviving
            // control behind it merely because that control existed before the
            // structural replacement.
            return false;
        }
        let raised =
            schnellui::widgets::foreground_dialog_for_widget(&mut self.scene, focus.target);
        let focused = schnellui::widgets::dispatch_focus(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            Some(focus.target),
        );
        let modality = schnellui::widgets::set_focus_ring_visible(
            &self.widgets,
            &mut self.scene,
            focus.target,
            focus.ring_visible,
        );
        // This is continuity, not a blur/focus interaction. In particular raw
        // terminal and browser surfaces must not receive WidgetGained on every
        // content remount.
        raised | focused | modality
    }

    /// Steps keyboard focus through the a11y tab order (SOUL §6.3): forward on
    /// Tab, backward on Shift+Tab, wrapping at either end. With nothing focused —
    /// or focus stranded on a widget that has left the order (e.g. it became
    /// disabled while focused) — enters the order at its first (or, backwards,
    /// last) widget. Returns `true` if focus moved (⇒ redraw).
    pub fn focus_step(&mut self, backwards: bool) -> bool {
        let scene = &self.scene;
        // A modal dialog owns the keyboard until it closes. Modeless dialogs
        // deliberately leave the global tab order untouched.
        let modal = schnellui::widgets::active_modal_panel(scene);
        let current = schnellui::a11y::focused(scene);
        let current_group = current.and_then(|cur| roving_group(scene, cur));
        // With nothing focused, a hand-off that cleared invisible focus leaves
        // the place the walk continues from.
        let start = current
            .is_none()
            .then(|| schnellui::widgets::nav_start(&self.widgets))
            .flatten();
        let next = schnellui::a11y::with_tab_order(scene, |order| {
            // A tab bar, radio group, list or table is one Tab stop: Tab
            // enters it at its chosen member (else its first) and leaves it
            // for the next control; arrows move within it.
            // A scroll viewport is a stop only when nothing inside it can take
            // focus, as in browsers: arrows and paging already scroll the
            // viewport around the focused control.
            let is_stop = |id: WidgetId| match roving_group(scene, id) {
                // A viewport with nothing to scroll has nothing for the
                // keyboard to do there either.
                None if scene.node(id).is_some_and(|n| n.kind == WidgetKind::Scroll) => {
                    schnellui::widgets::scroll_metrics(scene, id)
                        .is_some_and(|metrics| metrics.max_offset > 0.0)
                        && !order.iter().any(|&other| {
                            other != id && schnellui::widgets::is_in_subtree(scene, other, id)
                        })
                }
                None => true,
                Some(group) if Some(group) == current_group => false,
                Some(group) => roving_entry(scene, order, group) == Some(id),
            };
            let in_modal = |id: WidgetId| {
                modal.is_none_or(|p| {
                    schnellui::widgets::is_in_subtree(scene, id, p)
                        || schnellui::widgets::in_spotlight(scene, id)
                })
            };
            let in_scope = |id: &&WidgetId| in_modal(**id) && is_stop(**id);
            let first = || order.iter().find(in_scope).copied();
            let last = || order.iter().rev().find(in_scope).copied();
            let from_start = || {
                let start = start?;
                let position = order.iter().position(|id| *id == start.widget)?;
                // The point lies before `widget` when it was the lost control's
                // next neighbour, after it when its previous one.
                let (ahead, behind) = if start.before {
                    (&order[position..], &order[..position])
                } else {
                    (&order[position + 1..], &order[..=position])
                };
                if backwards {
                    behind.iter().rev().find(in_scope).copied().or_else(last)
                } else {
                    ahead.iter().find(in_scope).copied().or_else(first)
                }
            };
            // The focused member of a group is not itself a stop; it is
            // still where the walk starts.
            current
                .filter(|&cur| in_modal(cur))
                .and_then(|cur| {
                    let position = order.iter().position(|id| *id == cur)?;
                    if backwards {
                        order[..position]
                            .iter()
                            .rev()
                            .find(in_scope)
                            .copied()
                            .or_else(last)
                    } else {
                        order[position + 1..]
                            .iter()
                            .find(in_scope)
                            .copied()
                            .or_else(first)
                    }
                })
                .or_else(from_start)
                .or_else(|| if backwards { last() } else { first() })
        });
        match next {
            Some(n) => self.focus(Some(n)),
            None => false,
        }
    }

    /// Routes one resolved key press with **standard browser semantics**
    /// (SOUL §6.3) — the single keyboard path shared by the windowed loop and
    /// headless drives (Directive #5). Precedence mirrors a browser:
    ///
    /// 1. **Tab / Shift+Tab** walk the a11y tab order ([`App::focus_step`]).
    /// 2. A focused **editable** (text input / area) consumes its editing keys —
    ///    typing, arrows, Home/End, Backspace/Delete, Ctrl+A — and they never
    ///    leak to page scrolling. PageUp/PageDown fall through (as in a browser
    ///    input field).
    /// 3. A focused **slider** takes arrows (±1 step), PageUp/PageDown (±10),
    ///    Home/End (min/max) via [`widgets::dispatch_adjust`].
    /// 4. A focused **radio** takes arrows to move *and select* within its group.
    /// 5. **Enter / Space** activate the focused widget per the browser matrix
    ///    ([`widgets::dispatch_key_activate`]): button ← both, link ← Enter,
    ///    checkbox/switch/radio ← Space, tabs/items/rows/dropdowns ← both.
    /// 6. Anything left scrolls: arrows one notch, PageUp/PageDown/Space (and
    ///    Shift+Space) one page, Home/End to the boundary — targeting the scroll
    ///    viewport enclosing the focused widget, else the first viewport in the
    ///    tree (the "document" fallback).
    ///
    /// Returns `true` if anything changed (⇒ redraw).
    pub fn dispatch_key(&mut self, key: UiKey<'_>) -> bool {
        self.dispatch_key_inner(key, false)
    }

    pub(super) fn dispatch_key_inner(&mut self, key: UiKey<'_>, ime_commit: bool) -> bool {
        use widgets::{ActivateKey, Adjust, EditKey};

        self.keyboard_modality = true;
        // A drag in flight owns Escape before any focused handler sees it.
        if key == UiKey::Escape && self.cancel_drag() {
            return true;
        }
        if self.context_menu_is_open() {
            // A slider row takes Left and Right, a step, and Page Up and Page
            // Down, ten; Up and Down still walk the rows.
            if let Some(row) = self.focused_context_menu_row().filter(|&row| {
                self.scene.node(row).map(|node| node.kind) == Some(WidgetKind::Slider)
            }) {
                let adjust = match key {
                    UiKey::Right { .. } => Some(Adjust::Steps(1)),
                    UiKey::Left { .. } => Some(Adjust::Steps(-1)),
                    UiKey::PageUp => Some(Adjust::Steps(10)),
                    UiKey::PageDown => Some(Adjust::Steps(-10)),
                    _ => None,
                };
                if let Some(adjust) = adjust {
                    return schnellui::widgets::dispatch_adjust(
                        &self.widgets,
                        &mut self.scene,
                        row,
                        adjust,
                    );
                }
                if matches!(key, UiKey::Enter | UiKey::Space { .. }) {
                    return false;
                }
            }
            if let Some(changed) = self.step_context_menu(key) {
                return changed;
            }
            if matches!(key, UiKey::Enter | UiKey::Space { .. }) {
                if let Some(row) = self.focused_context_menu_row() {
                    return self.activate_context_menu_item(row).is_some();
                }
            }
            return self.dismiss_context_menu();
        }
        if self.dispatch_focused_key_handler(key) {
            return true;
        }
        let focused = self.focused_widget();
        let focused_kind = focused.and_then(|f| self.scene.node(f).map(|n| n.kind));
        // Enter, Backspace and Delete are named keys, so they never reach the
        // typed-character shortcut stage in the hosts. An app that bound '\r'
        // (a calculator's equals), '\u{8}' or '\u{7f}' gets them here, ahead
        // of the focused control, the way a typed character reaches shortcuts
        // first. Text fields keep all three, dropdowns keep Enter: they edit,
        // submit or pick there.
        let named_char = match key {
            UiKey::Enter => Some('\r'),
            UiKey::Backspace => Some('\u{8}'),
            UiKey::Delete => Some('\u{7f}'),
            _ => None,
        };
        if let Some(c) = named_char {
            let owned = match focused_kind {
                Some(WidgetKind::TextInput | WidgetKind::TextArea) => true,
                Some(WidgetKind::Dropdown | WidgetKind::DropdownOption) => key == UiKey::Enter,
                _ => false,
            };
            if !owned && self.dispatch_shortcut(crate::Shortcut::new(c, false, false, false)) {
                return true;
            }
        }
        let focused_combo = focused.filter(|id| {
            self.scene
                .a11y(*id)
                .is_some_and(|a| a11y::Role::from_u16(a.role) == a11y::Role::ComboBox)
        });
        if let Some(combo) = focused_combo {
            let expanded = self
                .scene
                .a11y(combo)
                .is_some_and(|a| a11y::StateFlags(a.state).contains(a11y::StateFlags::EXPANDED));
            match key {
                UiKey::Escape if expanded => {
                    // The field keeps focus, now with the ring: the keyboard closed it.
                    self.show_focus_ring();
                    return schnellui::widgets::dismiss_open_dropdowns(
                        &self.widgets,
                        &mut self.scene,
                        None,
                    );
                }
                // Enter or Down opens a closed list, as a native combo box
                // does; Down then walks into it.
                UiKey::Enter | UiKey::Down { shift: false } if !expanded => {
                    return schnellui::widgets::dispatch_click(
                        &self.widgets,
                        &mut self.scene,
                        combo,
                    );
                }
                UiKey::Down { shift: false } | UiKey::Up { shift: false } if expanded => {
                    let forward = matches!(key, UiKey::Down { .. });
                    let popup = self
                        .scene
                        .node(combo)
                        .and_then(|node| node.parent)
                        .and_then(|wrapper| self.scene.node(wrapper))
                        .and_then(|node| node.children.get(1).copied());
                    let option = popup.and_then(|popup| self.entry_option(popup, forward));
                    if let Some(option) = option {
                        return self.focus(Some(option));
                    }
                }
                _ => {}
            }
        }
        if key == UiKey::Escape {
            return self.dispatch_escape().unwrap_or(false);
        }
        if let UiKey::Tab { shift } = key {
            return self.focus_step(shift);
        }
        // Native HTML's `:focus-visible` follows input modality. Any real
        // keyboard interaction promotes an existing pointer focus to a visible
        // keyboard focus before routing the key.
        let focus_visible = focused
            .map(|id| {
                schnellui::widgets::dispatch_focus(
                    &self.widgets,
                    &mut self.scene,
                    &mut self.text,
                    &mut self.atlas,
                    Some(id),
                )
            })
            .unwrap_or(false);

        match focused_kind {
            // A focused editable consumes its keys (browser: keys in a field
            // never scroll the page); PageUp/PageDown fall through below.
            Some(WidgetKind::TextInput) | Some(WidgetKind::TextArea) => {
                if key == UiKey::Enter && focused_kind == Some(WidgetKind::TextInput) {
                    let id = focused.expect("focused text input");
                    if let Some(changed) =
                        schnellui::widgets::dispatch_submit(&self.widgets, &self.scene, id)
                    {
                        return focus_visible | changed;
                    }
                    // No handler of its own: Enter submits the enclosing form,
                    // the way a browser submits a form from one of its fields.
                    if let Some(form) =
                        schnellui::widgets::implicit_submit_form(&self.widgets, &self.scene, id)
                    {
                        schnellui::widgets::request_submit(&self.widgets, form);
                        return focus_visible | self.run_pending_submit();
                    }
                }
                let edit = match key {
                    // Preserve key handlers and focus behavior, but give each
                    // committed composition its own undo step, like a paste.
                    UiKey::Char(t) if ime_commit => return focus_visible | self.paste_text(t),
                    UiKey::Char(t) => Some(EditKey::Insert(t)),
                    UiKey::Space { .. } => Some(EditKey::Insert(" ")),
                    UiKey::Backspace => Some(EditKey::Backspace),
                    UiKey::Delete => Some(EditKey::Delete),
                    UiKey::Left { shift, ctrl } => Some(EditKey::Left {
                        select: shift,
                        word: ctrl,
                    }),
                    UiKey::Right { shift, ctrl } => Some(EditKey::Right {
                        select: shift,
                        word: ctrl,
                    }),
                    UiKey::Up { shift } => Some(EditKey::Up { select: shift }),
                    UiKey::Down { shift } => Some(EditKey::Down { select: shift }),
                    UiKey::Home { shift, ctrl: false } => Some(EditKey::Home { select: shift }),
                    UiKey::End { shift, ctrl: false } => Some(EditKey::End { select: shift }),
                    UiKey::Home { shift, ctrl: true } => Some(EditKey::DocStart { select: shift }),
                    UiKey::End { shift, ctrl: true } => Some(EditKey::DocEnd { select: shift }),
                    UiKey::Enter => Some(EditKey::Enter),
                    UiKey::SelectAll => Some(EditKey::SelectAll),
                    UiKey::Undo => Some(EditKey::Undo),
                    UiKey::Redo => Some(EditKey::Redo),
                    UiKey::PageUp
                    | UiKey::PageDown
                    | UiKey::Tab { .. }
                    | UiKey::Escape
                    | UiKey::Control(_) => None,
                };
                if let Some(e) = edit {
                    return focus_visible | self.dispatch_edit_key(e);
                }
            }
            // A focused splitter takes the arrows along its axis and Home and
            // End (WAI-ARIA window splitter); others go on to the page.
            Some(_)
                if focused.is_some_and(|f| {
                    schnellui::widgets::splitter_is_vertical(&self.widgets, f).is_some()
                }) =>
            {
                let f = focused.expect("focused splitter");
                let vertical =
                    schnellui::widgets::splitter_is_vertical(&self.widgets, f).expect("a splitter");
                let adjust = match key {
                    UiKey::Right { .. } if vertical => Some(Adjust::Steps(1)),
                    UiKey::Left { .. } if vertical => Some(Adjust::Steps(-1)),
                    UiKey::Down { .. } if !vertical => Some(Adjust::Steps(1)),
                    UiKey::Up { .. } if !vertical => Some(Adjust::Steps(-1)),
                    UiKey::Home { .. } => Some(Adjust::ToMin),
                    UiKey::End { .. } => Some(Adjust::ToMax),
                    _ => None,
                };
                if let Some(a) = adjust {
                    return focus_visible
                        | schnellui::widgets::dispatch_adjust(
                            &self.widgets,
                            &mut self.scene,
                            f,
                            a,
                        );
                }
            }
            // A focused slider takes the range keys (browser `<input type=range>`).
            Some(WidgetKind::Slider) => {
                let adjust = match key {
                    UiKey::Right { .. } | UiKey::Up { .. } => Some(Adjust::Steps(1)),
                    UiKey::Left { .. } | UiKey::Down { .. } => Some(Adjust::Steps(-1)),
                    UiKey::PageUp => Some(Adjust::Steps(10)),
                    UiKey::PageDown => Some(Adjust::Steps(-10)),
                    UiKey::Home { .. } => Some(Adjust::ToMin),
                    UiKey::End { .. } => Some(Adjust::ToMax),
                    _ => None,
                };
                if let Some(a) = adjust {
                    return focus_visible
                        | schnellui::widgets::dispatch_adjust(
                            &self.widgets,
                            &mut self.scene,
                            focused.expect("focused slider"),
                            a,
                        );
                }
            }
            // Arrows walk the members of a tab bar, list or table: focus
            // moves, selection waits for Enter or Space (manual activation).
            Some(WidgetKind::Tab)
            | Some(WidgetKind::ListItem)
            | Some(WidgetKind::TableRow)
            | Some(WidgetKind::DropdownOption) => {
                // Left and Right fold and unfold a tree branch row.
                if let (Some(WidgetKind::Tab), UiKey::Left { .. } | UiKey::Right { .. }) =
                    (focused_kind, key)
                {
                    let expand = matches!(key, UiKey::Right { .. });
                    if let Some(changed) = schnellui::widgets::dispatch_branch_fold(
                        &self.widgets,
                        &mut self.scene,
                        focused.expect("focused tab"),
                        expand,
                    ) {
                        return focus_visible | changed;
                    }
                }
                let step = match key {
                    UiKey::Right { .. } | UiKey::Down { .. } => Some(RovingStep::By(1)),
                    UiKey::Left { .. } | UiKey::Up { .. } => Some(RovingStep::By(-1)),
                    UiKey::Home { .. } => Some(RovingStep::First),
                    UiKey::End { .. } => Some(RovingStep::Last),
                    _ => None,
                };
                if let Some(step) = step {
                    let id = focused.expect("focused group member");
                    if let Some(next) = roving_target(&self.scene, id, step) {
                        return focus_visible | self.focus(Some(next));
                    }
                }
            }
            // The buttons a `List` makes one Tab stop (a room list's rows, the names
            // in a timeline) are walked with the arrows too: one stop the arrows
            // could not leave held the keyboard on one row.
            Some(WidgetKind::Button)
                if focused.is_some_and(|id| roving_group(&self.scene, id).is_some()) =>
            {
                let step = match key {
                    UiKey::Right { .. } | UiKey::Down { .. } => Some(RovingStep::By(1)),
                    UiKey::Left { .. } | UiKey::Up { .. } => Some(RovingStep::By(-1)),
                    UiKey::Home { .. } => Some(RovingStep::First),
                    UiKey::End { .. } => Some(RovingStep::Last),
                    _ => None,
                };
                if let Some(step) = step {
                    let id = focused.expect("focused list button");
                    if let Some(next) = roving_target(&self.scene, id, step) {
                        return focus_visible | self.focus(Some(next));
                    }
                }
            }
            // Arrows on a focused radio move focus *and* selection within the
            // group (the browser radio-group contract), or focus only for a
            // radio built with `arrows_select(false)`.
            Some(WidgetKind::Radio) => {
                let dir = match key {
                    UiKey::Right { .. } | UiKey::Down { .. } => Some(1i32),
                    UiKey::Left { .. } | UiKey::Up { .. } => Some(-1i32),
                    _ => None,
                };
                if let Some(d) = dir {
                    return focus_visible | self.radio_step(focused.expect("focused radio"), d);
                }
            }
            _ => {}
        }

        // Enter / Space activation per the browser matrix. A consumed activation
        // stops here even when it changed nothing (Space on a focused button
        // never scrolls the page).
        let activate = match key {
            UiKey::Enter => Some(ActivateKey::Enter),
            UiKey::Space { .. } => Some(ActivateKey::Space),
            _ => None,
        };
        if let (Some(f), Some(k)) = (focused, activate) {
            // A menu button opens its menu with focus on the first row, the
            // keyboard half of what a click on it does.
            if schnellui::widgets::context_menu_trigger_source(&self.widgets, f).is_some() {
                let opened = self.dispatch_click(f);
                if opened {
                    self.menu_opened_from_keyboard(f);
                }
                return focus_visible | opened;
            }
            if let Some(changed) =
                schnellui::widgets::dispatch_key_activate(&self.widgets, &mut self.scene, f, k)
            {
                return focus_visible | changed | self.run_pending_submit();
            }
        }

        // Page scrolling — the browser document-scroll fallback. A focused scroll
        // viewport scrolls itself; otherwise the viewport enclosing the focused
        // widget, else the first viewport in the tree. A reveal an edit queued
        // for the next frame runs first, or it would scroll back after this.
        // A page is the viewport's height in the window as it is now, so a
        // resize or a rebuild that has not been laid out yet is laid out first.
        self.settle_before_scroll();
        let target = if focused_kind == Some(WidgetKind::Scroll) {
            focused
        } else {
            focused
                .and_then(|f| schnellui::widgets::enclosing_scroll(&self.scene, f))
                .or_else(
                    || match schnellui::widgets::active_modal_panel(&self.scene) {
                        Some(panel) => schnellui::widgets::first_scroll_in(&self.scene, panel),
                        None => schnellui::widgets::first_scroll(&self.scene),
                    },
                )
        };
        let Some(sv) = target else {
            return focus_visible;
        };
        // One "page" is the viewport height minus a notch of overlap for context.
        let page = (self.scene.layout(sv).map(|b| b.rect.height).unwrap_or(0.0) - SCROLL_STEP)
            .max(SCROLL_STEP);
        let delta = match key {
            UiKey::Up { .. } => -SCROLL_STEP,
            UiKey::Down { .. } => SCROLL_STEP,
            UiKey::PageUp => -page,
            UiKey::PageDown => page,
            UiKey::Space { shift: false } => page,
            UiKey::Space { shift: true } => -page,
            UiKey::Home { .. } => -SCROLL_TO_END,
            UiKey::End { .. } => SCROLL_TO_END,
            _ => return focus_visible,
        };
        focus_visible
            | schnellui::widgets::dispatch_scroll(&self.widgets, &mut self.scene, sv, delta)
    }

    /// Moves focus and selection one radio over within the focused radio's group
    /// (SOUL §6.3), wrapping — the standard browser radio-group arrows. `dir` is
    /// `±1`. Returns `true` if anything changed.
    pub(crate) fn radio_step(&mut self, id: scene::WidgetId, dir: i32) -> bool {
        let Some(parent) = self.scene.node(id).and_then(|n| n.parent) else {
            return false;
        };
        let radios: Vec<scene::WidgetId> = self
            .scene
            .node(parent)
            .map(|n| {
                n.children
                    .iter()
                    .copied()
                    .filter(|&c| self.scene.node(c).map(|cn| cn.kind) == Some(WidgetKind::Radio))
                    .collect()
            })
            .unwrap_or_default();
        let Some(pos) = radios.iter().position(|&r| r == id) else {
            return false;
        };
        if radios.len() < 2 {
            return false;
        }
        let len = radios.len() as i32;
        let next = radios[((pos as i32 + dir).rem_euclid(len)) as usize];
        let mut changed = self.focus(Some(next));
        if schnellui::widgets::radio_arrows_select(&self.widgets, next) {
            changed |= schnellui::widgets::dispatch_click(&self.widgets, &mut self.scene, next);
        }
        changed
    }

    /// Whether the focused widget wears the keyboard focus ring. A focused
    /// terminal counts as not wearing one: keys typed into it are text for
    /// its program, not navigation, so an overlay opened from it starts
    /// without a ring until the first navigation key.
    pub(crate) fn focus_ring_shown(&self) -> bool {
        self.focused_widget().is_some_and(|id| {
            self.scene
                .node(id)
                .is_some_and(|node| node.kind != scene::WidgetKind::TerminalGrid)
                && schnellui::widgets::focus_ring_visible(&self.widgets, id)
        })
    }

    /// Whether focus that moves on from the focused control, after a structural
    /// replacement, keeps the keyboard ring. A text field wears the ring after a
    /// pointer press too, as browsers draw it, so its ring says nothing about the
    /// keyboard: from a text field the ring goes on only while the keyboard was
    /// the last input. A panel that opens while the user clicked into a field
    /// and typed nothing then gets no ring.
    pub(crate) fn handoff_ring(&self) -> bool {
        let from_text = self.focused_widget().is_some_and(|id| {
            self.scene.node(id).is_some_and(|node| {
                matches!(
                    node.kind,
                    scene::WidgetKind::TextInput | scene::WidgetKind::TextArea
                )
            })
        });
        self.focus_ring_shown() && (!from_text || self.keyboard_modality)
    }

    /// Shows the keyboard ring on the focused control: a key closed something that
    /// leaves focus where it is.
    fn show_focus_ring(&mut self) {
        if let Some(id) = self.focused_widget() {
            let _ = schnellui::widgets::set_focus_ring_visible(
                &self.widgets,
                &mut self.scene,
                id,
                true,
            );
        }
    }

    /// Focuses `target` without the keyboard focus ring, as a pointer press
    /// would: for a host that puts focus into an overlay it opened itself.
    /// The first navigation key shows the ring.
    pub fn focus_without_ring(&mut self, target: Option<scene::WidgetId>) -> bool {
        match target {
            Some(target) => self.focus_ringed(target, false, true),
            None => self.focus(None),
        }
    }

    /// Focuses the first control in the widget `reference` names, as
    /// [`Self::focus_without_ring`] does: for a host whose first screen asks
    /// for one thing and hands that field the keyboard when the window opens.
    /// Returns `false` when nothing carries `reference` or focus did not move.
    pub fn focus_ref_without_ring(&mut self, reference: scene::ComponentRef) -> bool {
        let Some(widget) = self.scene.resolve_ref(reference) else {
            return false;
        };
        let widget = self.first_focusable_in(widget).unwrap_or(widget);
        self.focus_without_ring(Some(widget))
    }

    /// Focuses `target` after a structural replacement, with the ring shown
    /// only when `ring_visible`: the state of the focus before the
    /// replacement. Opening an overlay with the pointer or from a terminal
    /// then focuses its first control without a keyboard ring, as native
    /// `:focus-visible` does; Tab or an arrow key brings the ring back.
    pub(crate) fn focus_after_replacement(
        &mut self,
        target: scene::WidgetId,
        ring_visible: bool,
    ) -> bool {
        self.focus_ringed(target, ring_visible, false)
    }

    /// Focuses `target` with the ring shown only when `ring_visible`, and
    /// leaves the keyboard modality as it was.
    fn focus_ringed(
        &mut self,
        target: scene::WidgetId,
        ring_visible: bool,
        dismiss_dropdowns: bool,
    ) -> bool {
        let modality = self.keyboard_modality;
        let changed = self.focus_with(Some(target), dismiss_dropdowns);
        self.keyboard_modality = modality;
        changed
            | schnellui::widgets::set_focus_ring_visible(
                &self.widgets,
                &mut self.scene,
                target,
                ring_visible,
            )
    }

    /// The widget currently holding keyboard focus, if any (SOUL §6.2).
    pub fn focused_widget(&self) -> Option<scene::WidgetId> {
        schnellui::a11y::focused(&self.scene)
    }

    /// The focused widget when it wears the keyboard's focus ring. A pointer or
    /// a mount can focus a control without the ring, and then this is `None`.
    pub fn focus_ring_target(&self) -> Option<scene::WidgetId> {
        self.focused_widget()
            .filter(|&id| schnellui::widgets::focus_ring_visible(&self.widgets, id))
    }

    /// Routes one text-editing key to the **focused** text input (SOUL §6.3) —
    /// the windowed keyboard path, also callable headlessly by tests/agents
    /// (Directive #5). Returns `true` if anything changed (⇒ redraw).
    pub fn dispatch_edit_key(&mut self, key: widgets::EditKey<'_>) -> bool {
        let Some(id) = schnellui::a11y::focused(&self.scene) else {
            return false;
        };
        self.settle_before_edit();
        let changed = schnellui::widgets::dispatch_edit_key(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            id,
            key,
        );
        if changed {
            self.refresh_combobox_filter(id);
        }
        changed
    }

    /// Returns the selected text in the focused text input or text area.
    /// A password field gives none, so copy and cut take nothing from it.
    pub fn selected_text(&self) -> Option<String> {
        let id = schnellui::a11y::focused(&self.scene)?;
        schnellui::widgets::selected_text(&self.widgets, &self.scene, id)
    }

    pub(crate) fn selected_text_for(&self, id: scene::WidgetId) -> Option<String> {
        schnellui::widgets::selected_text(&self.widgets, &self.scene, id)
    }

    /// Deletes the active selection in the focused editable. This is the
    /// mutation half of a native Cut operation; callers should first place
    /// [`App::selected_text`] on their platform clipboard.
    pub fn delete_text_selection(&mut self) -> bool {
        let Some(id) = schnellui::a11y::focused(&self.scene) else {
            return false;
        };
        self.delete_text_selection_for(id)
    }

    pub(crate) fn delete_text_selection_for(&mut self, id: scene::WidgetId) -> bool {
        self.settle_before_edit();
        let changed = schnellui::widgets::delete_text_selection(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            id,
        );
        if changed {
            self.refresh_combobox_filter(id);
        }
        changed
    }

    /// Pastes plain text into the focused editable, replacing its selection.
    pub fn paste_text(&mut self, text: &str) -> bool {
        let Some(id) = schnellui::a11y::focused(&self.scene) else {
            return false;
        };
        self.paste_text_for(id, text)
    }

    /// Inserts `text` at the caret of the text input or text area `target`
    /// names, replacing its selection. The editable need not have the focus,
    /// so a picker beside a text area can add to it. See
    /// [`insert_text`](schnellui::widgets::insert_text).
    pub fn insert_text(&mut self, target: scene::ComponentRef, text: &str) -> bool {
        let Some(id) = self.scene.resolve_ref(target) else {
            return false;
        };
        self.paste_text_for(id, text)
    }

    /// Reads the caret of the text input or text area `target` names.
    pub fn text_caret(&self, target: scene::ComponentRef) -> Option<schnellui::widgets::TextCaret> {
        let id = self.scene.resolve_ref(target)?;
        schnellui::widgets::text_caret(&self.widgets, &self.scene, id)
    }

    pub(crate) fn paste_text_for(&mut self, id: scene::WidgetId, text: &str) -> bool {
        self.settle_before_edit();
        let changed = schnellui::widgets::dispatch_paste(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            id,
            text,
        );
        if changed {
            self.refresh_combobox_filter(id);
        }
        changed
    }

    /// Where Down (`forward`) or Up lands from the trigger of an open popup:
    /// the visible option after (before) the chosen one, wrapping like the
    /// arrows inside the popup do, else the first (last) visible option when
    /// nothing is chosen. Looks through the scroll viewport or padded surface
    /// around the rows.
    fn entry_option(&self, popup: scene::WidgetId, forward: bool) -> Option<scene::WidgetId> {
        let mut options = Vec::new();
        self.collect_options(popup, &mut options);
        let len = options.len();
        let chosen = options.iter().position(|&(_, selected)| selected);
        let index = match (chosen, forward) {
            (Some(at), true) => (at + 1) % len,
            (Some(at), false) => (at + len - 1) % len,
            (None, true) => 0,
            (None, false) => len.checked_sub(1)?,
        };
        options.get(index).map(|&(id, _)| id)
    }

    /// Walks a popup in order for visible options, with whether each is chosen.
    fn collect_options(&self, id: scene::WidgetId, out: &mut Vec<(scene::WidgetId, bool)>) {
        let Some(node) = self.scene.node(id) else {
            return;
        };
        for &child in &node.children {
            let option = self
                .scene
                .a11y(child)
                .filter(|a| a11y::Role::from_u16(a.role) == a11y::Role::ListBoxOption);
            match option {
                Some(semantics) => {
                    if self.scene.is_effectively_visible(child) {
                        let selected =
                            a11y::StateFlags(semantics.state).contains(a11y::StateFlags::SELECTED);
                        out.push((child, selected));
                    }
                }
                None => self.collect_options(child, out),
            }
        }
    }

    /// An edit before this one that changed its area's size still waits for
    /// the layout that gives it that size to show the caret. That layout and
    /// reveal run first, as they do when a frame comes between the two edits:
    /// a cut that empties a scrolled area pulls its viewport up, and the paste
    /// after it reveals the caret from there, however fast the two come.
    fn settle_before_edit(&mut self) {
        if !self.settling && schnellui::widgets::pending_reveal(&self.widgets).is_some() {
            let _ = self.settle_frame();
        }
    }

    pub(crate) fn refresh_combobox_filter(&mut self, id: scene::WidgetId) {
        if schnellui::widgets::refresh_combobox_filter(
            &self.widgets,
            &mut self.scene,
            &mut self.layout,
            &mut self.text,
            &mut self.atlas,
            id,
        ) {
            self.laid_out = false;
        }
    }

    pub(crate) fn select_all_text_for(&mut self, id: scene::WidgetId) -> bool {
        schnellui::widgets::dispatch_edit_key(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            id,
            widgets::EditKey::SelectAll,
        )
    }

    /// Opens a widget's configured context menu at a logical window point.
    /// `can_paste` lets a host disable Paste for editable menu sources when its
    /// clipboard has no text.
    pub fn open_context_menu(
        &mut self,
        id: scene::WidgetId,
        position: scene::Point,
        can_paste: bool,
    ) -> bool {
        let anchor = scene::Rect::new(position.x, position.y, 0.0, 0.0);
        self.open_context_menu_anchored(id, anchor, can_paste)
    }

    /// Opens a widget's configured context menu hanging from `anchor`, a
    /// logical window rect: below it when the menu fits, above it when not.
    pub fn open_context_menu_anchored(
        &mut self,
        id: scene::WidgetId,
        anchor: scene::Rect,
        can_paste: bool,
    ) -> bool {
        schnellui::widgets::open_context_menu(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            id,
            anchor,
            self.size,
            self.scale,
            can_paste,
        )
    }

    /// What a menu a keyboard or AccessKit request opens hangs from: `source`
    /// as drawn, in window coordinates. Its layout box is in content space,
    /// which a scrolled view moves.
    pub(crate) fn context_menu_anchor(&self, source: scene::WidgetId) -> scene::Rect {
        let offset = self.scene.composited_offset(source);
        self.scene
            .layout(source)
            .map(|layout| scene::Rect {
                x: layout.rect.x + offset.x,
                y: layout.rect.y + offset.y,
                ..layout.rect
            })
            .unwrap_or_default()
    }

    /// Backward-compatible spelling for opening an editable context menu.
    pub fn open_text_context_menu(
        &mut self,
        id: scene::WidgetId,
        position: scene::Point,
        can_paste: bool,
    ) -> bool {
        self.open_context_menu(id, position, can_paste)
    }

    /// Dismisses the active transient context menu. Focus on one of its rows
    /// goes back to the control that opened it from the keyboard.
    pub fn dismiss_context_menu(&mut self) -> bool {
        let back = self.menu_focus_return();
        let dismissed = schnellui::widgets::dismiss_context_menu(&self.widgets, &mut self.scene);
        dismissed | back.is_some_and(|id| self.focus_after_replacement(id, self.keyboard_modality))
    }

    /// A wheel turned while a dropdown or combo list is open. Over a list it
    /// scrolls the list if the list overflows and is otherwise spent on it; the
    /// page beneath never moves. Anywhere else it closes the lists, picks
    /// nothing, and is spent doing so, as it is for a context menu. Focus goes
    /// back to the trigger with the ring the last input gave it. `None` when no
    /// list is open, and the wheel goes on to the page.
    pub(crate) fn wheel_on_open_list(&mut self, point: scene::Point, delta_y: f32) -> Option<bool> {
        let lists = schnellui::widgets::open_lists(&self.scene);
        if lists.is_empty() {
            return None;
        }
        let over = |scene: &Scene, id: scene::WidgetId| {
            lists
                .iter()
                .any(|list| schnellui::widgets::is_in_subtree(scene, id, list.popup))
        };
        let hit = schnellui::widgets::hit_test(&self.widgets, &self.scene, point);
        if hit.is_some_and(|hit| over(&self.scene, hit)) {
            // Only a viewport inside the list takes it: at its end the wheel is
            // still the list's, and does not chain out to the page.
            let moved = schnellui::widgets::hit_test_scroll_in(&self.widgets, &self.scene, point)
                .filter(|&scroll| over(&self.scene, scroll))
                .is_some_and(|scroll| {
                    schnellui::widgets::dispatch_scroll(
                        &self.widgets,
                        &mut self.scene,
                        scroll,
                        delta_y,
                    )
                });
            return Some(moved);
        }
        let mut changed = false;
        for list in &lists {
            if self.focused_widget() != Some(list.trigger) {
                changed |= self.focus_after_replacement(list.trigger, self.keyboard_modality);
            }
        }
        changed |= schnellui::widgets::dismiss_open_dropdowns(&self.widgets, &mut self.scene, None);
        Some(changed)
    }

    /// Escape's ladder, the same from the keyboard path and the window: a
    /// content drag or composition is cancelled first, then an open menu closes,
    /// then any open dropdown or combo list, then the top dialog. `None`
    /// when nothing took it.
    pub(crate) fn dispatch_escape(&mut self) -> Option<bool> {
        if self.cancel_drag() {
            return Some(true);
        }
        // A platform may send Escape before the empty preedit. Consume
        // it here so cancelling a composition cannot dismiss its dialog.
        if self.show_preedit("", None) {
            return Some(true);
        }
        // A spotlight is above everything else that answers Escape.
        if let Some(result) =
            schnellui::widgets::dispatch_spotlight_escape(&self.widgets, &self.scene)
        {
            return Some(result);
        }
        if self.context_menu_is_open() {
            return Some(self.dismiss_context_menu());
        }
        // Escape on an option of an open list goes back to the field that
        // opened it, as a pick does, so focus never stays on a row that
        // closes under it.
        let trigger = self
            .focused_widget()
            .filter(|id| {
                self.scene.a11y(*id).is_some_and(|semantics| {
                    a11y::Role::from_u16(semantics.role) == a11y::Role::ListBoxOption
                })
            })
            .and_then(|id| crate::owning_combo_trigger(&self.scene, id));
        if schnellui::widgets::dismiss_open_dropdowns(&self.widgets, &mut self.scene, None) {
            if let Some(trigger) = trigger {
                let _ = self.focus_with(Some(trigger), false);
            }
            self.show_focus_ring();
            return Some(true);
        }
        if let Some(result) =
            schnellui::widgets::dispatch_dialog_escape(&self.widgets, &mut self.scene)
        {
            return Some(result);
        }
        if self
            .escape_handler
            .as_mut()
            .is_some_and(|handler| handler())
        {
            return Some(true);
        }
        // A docked region is no dialog. Escape inside it hands focus back.
        let (opener, ring) = self.region_escape_target()?;
        Some(self.focus_after_replacement(opener, ring))
    }

    /// Records `opener` as the control a keyboard-opened menu returns focus
    /// to and moves focus to the menu's first enabled row.
    pub(crate) fn menu_opened_from_keyboard(&mut self, opener: scene::WidgetId) -> bool {
        schnellui::widgets::set_context_menu_opener(&self.widgets, opener);
        let rows = schnellui::widgets::context_menu_enabled_rows(&self.widgets, &self.scene);
        rows.first().is_some_and(|&row| self.focus(Some(row)))
    }

    /// Where the open menu's focused row sits among its enabled rows, if a
    /// row holds focus.
    pub(crate) fn focused_context_menu_row_index(&self) -> Option<usize> {
        let row = self.focused_context_menu_row()?;
        schnellui::widgets::context_menu_enabled_rows(&self.widgets, &self.scene)
            .iter()
            .position(|&id| id == row)
    }

    /// Opens a menu a rebuild closed, as it was: on the source's counterpart,
    /// returning focus to the same control, with the keyboard on the same row.
    pub(crate) fn reopen_menu(&mut self, menu: ReopenMenu) {
        if !self.open_context_menu_anchored(menu.source, menu.anchor, menu.can_paste) {
            return;
        }
        if let Some(opener) = menu.opener.filter(|&id| self.scene.node(id).is_some()) {
            schnellui::widgets::set_context_menu_opener(&self.widgets, opener);
        }
        let rows = schnellui::widgets::context_menu_enabled_rows(&self.widgets, &self.scene);
        if let Some(&row) = menu.row.and_then(|i| rows.get(i)) {
            let _ = self.focus(Some(row));
        }
    }

    /// The open menu row that holds focus, if any.
    pub(crate) fn focused_context_menu_row(&self) -> Option<scene::WidgetId> {
        self.focused_widget()
            .filter(|&id| schnellui::widgets::context_menu_item(&self.widgets, &self.scene, id))
    }

    /// Moves the keyboard's row of an open menu to the row the pointer
    /// moved onto, so a menu never shows two current rows and the next
    /// arrow steps from the one under the pointer. Only once the keys
    /// hold a row: before that, hover alone marks the pointer's row.
    fn follow_pointer_in_menu(&mut self, hit: Option<scene::WidgetId>) -> bool {
        let Some(hit) = hit else {
            return false;
        };
        if !self.context_menu_is_open() {
            return false;
        }
        let Some(focused) = self.focused_context_menu_row() else {
            return false;
        };
        let rows = schnellui::widgets::context_menu_enabled_rows(&self.widgets, &self.scene);
        let Some(row) = rows
            .iter()
            .copied()
            .find(|&row| schnellui::widgets::is_in_subtree(&self.scene, hit, row))
        else {
            return false;
        };
        if row == focused {
            return false;
        }
        self.focus(Some(row))
    }

    /// Walks focus through the open menu's enabled rows: Down and Up step
    /// and wrap, Home and End jump to the ends. `None` for any other key.
    pub(crate) fn step_context_menu(&mut self, key: UiKey<'_>) -> Option<bool> {
        let rows = schnellui::widgets::context_menu_enabled_rows(&self.widgets, &self.scene);
        let last = rows.len().checked_sub(1)?;
        let at = self
            .focused_context_menu_row()
            .and_then(|id| rows.iter().position(|&row| row == id));
        // Before the keyboard has a row, arrows step from the row under the
        // pointer, else from the chosen one, as a native menu of choices
        // does: Down picks the next row rather than landing on the first.
        // The host takes hover off before a navigation key arrives, so the
        // row is found from where the pointer rests.
        let pointed = self.pointer_hit.get().and_then(|hit| hit.hit);
        let from = at
            .or_else(|| {
                let pointed = pointed?;
                rows.iter()
                    .position(|&row| schnellui::widgets::is_in_subtree(&self.scene, pointed, row))
            })
            .or_else(|| {
                rows.iter().position(|&row| {
                    self.scene.a11y(row).is_some_and(|a| {
                        a11y::StateFlags(a.state).contains(a11y::StateFlags::SELECTED)
                    })
                })
            });
        let next = match key {
            UiKey::Down { .. } => from.map_or(0, |i| if i == last { 0 } else { i + 1 }),
            UiKey::Up { .. } => from.map_or(last, |i| if i == 0 { last } else { i - 1 }),
            UiKey::Home { .. } => 0,
            UiKey::End { .. } => last,
            _ => return None,
        };
        if at.is_none() {
            // A menu opened by the pointer starts its keyboard walk here and
            // returns focus to whatever held it.
            if let Some(opener) = self.focused_widget() {
                schnellui::widgets::set_context_menu_opener(&self.widgets, opener);
            }
        }
        Some(self.focus(Some(rows[next])))
    }

    /// Where focus goes when the open menu closes: the opener, if focus is on
    /// one of the menu's rows and the opener is still mounted.
    fn menu_focus_return(&self) -> Option<scene::WidgetId> {
        self.focused_context_menu_row()?;
        schnellui::widgets::context_menu_opener(&self.widgets)
            .filter(|&id| self.scene.node(id).is_some())
    }

    /// A pointer press at `point` on `id`, a slider row of the open menu: it
    /// takes focus and jumps to the press. The host then drags it as any
    /// slider. `None` when `id` is no such row, else whether anything changed.
    pub fn press_context_menu_slider(
        &mut self,
        id: scene::WidgetId,
        point: scene::Point,
    ) -> Option<bool> {
        let slider = schnellui::widgets::context_menu_item(&self.widgets, &self.scene, id)
            && self.scene.node(id).map(|node| node.kind) == Some(WidgetKind::Slider);
        if !slider {
            return None;
        }
        if self.focused_context_menu_row().is_none() {
            // Focus goes back where it was when the menu closes.
            if let Some(opener) = self.focused_widget() {
                schnellui::widgets::set_context_menu_opener(&self.widgets, opener);
            }
        }
        let focused = self.pointer_focus(Some(id));
        Some(focused | self.dispatch_slider_pointer(id, point))
    }

    /// Whether a transient context menu is currently open.
    pub fn context_menu_is_open(&self) -> bool {
        schnellui::widgets::context_menu_is_open(&self.widgets)
    }

    /// Activates an open context-menu row. Custom callbacks fire here and
    /// Select All is applied. Cut, Copy and Paste wait in
    /// [`App::take_pending_clipboard`] for the host that owns the clipboard,
    /// whichever input (pointer, key or accessibility action) picked the row.
    pub fn activate_context_menu_item(
        &mut self,
        id: scene::WidgetId,
    ) -> Option<widgets::ContextMenuActivation> {
        let back = self.menu_focus_return();
        let activation =
            schnellui::widgets::activate_context_menu_item(&self.widgets, &mut self.scene, id)?;
        // A row that keeps the menu open keeps the keyboard on it too.
        let back = back.filter(|_| !self.context_menu_is_open());
        if let Some(back) = back {
            let _ = self.focus_after_replacement(back, self.keyboard_modality);
        }
        match activation.action {
            widgets::ContextMenuAction::SelectAll => {
                let _ = self.select_all_text_for(activation.source);
            }
            widgets::ContextMenuAction::Cut
            | widgets::ContextMenuAction::Copy
            | widgets::ContextMenuAction::Paste => self.pending_clipboard = Some(activation),
            widgets::ContextMenuAction::Custom => {}
        }
        Some(activation)
    }

    /// The clipboard command a context-menu row asked for, if any. A host
    /// calls this after every dispatch and performs it on its clipboard.
    pub fn take_pending_clipboard(&mut self) -> Option<widgets::ContextMenuActivation> {
        self.pending_clipboard.take()
    }

    /// Places the caret (press) or extends the selection (`extend`: drag /
    /// shift-click) on a text input from a pointer position in **logical** window
    /// coordinates (SOUL §6.3). Returns `true` if the caret/selection moved.
    pub fn dispatch_text_pointer(
        &mut self,
        id: scene::WidgetId,
        p: scene::Point,
        extend: bool,
    ) -> bool {
        schnellui::widgets::dispatch_text_pointer(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            id,
            p,
            extend,
        )
    }

    /// Applies a semantic pointer-selection gesture to a text input or area.
    /// Native hosts use this for double-click word selection, triple-click line
    /// selection, and unit-preserving drag extension.
    pub fn dispatch_text_pointer_action(
        &mut self,
        id: scene::WidgetId,
        p: scene::Point,
        action: widgets::TextPointerAction,
    ) -> bool {
        schnellui::widgets::dispatch_text_pointer_action(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            id,
            p,
            action,
        )
    }

    /// Scrubs the slider under `point`, if any, to the corresponding range value.
    /// This is the headless/testable counterpart of the windowed pointer path.
    pub fn dispatch_slider_pointer(&mut self, id: scene::WidgetId, point: scene::Point) -> bool {
        schnellui::widgets::dispatch_slider_pointer(&self.widgets, &mut self.scene, id, point)
    }

    /// Dispatches a click to a previously resolved widget id.
    pub fn dispatch_click(&mut self, id: scene::WidgetId) -> bool {
        if let Some(source) = schnellui::widgets::context_menu_trigger_source(&self.widgets, id) {
            // Trigger button wants to open its source's menu. Mirror the
            // keyboard ShowContextMenu path: anchor at the source's bottom-left
            // and enable paste for editable sources when the clipboard has text.
            let anchor = self.context_menu_anchor(source);
            // For trigger-sourced opens we always probe clipboard once (editable
            // Paste gating mirrors the generic Action::ShowContextMenu handler).
            let can_paste = true;
            return self.open_context_menu_anchored(source, anchor, can_paste);
        }
        let clicked = schnellui::widgets::dispatch_click(&self.widgets, &mut self.scene, id);
        clicked | self.run_pending_submit()
    }

    /// Runs the form submit a submit button or Enter asked for since the last
    /// call: marks every missing required field invalid and focuses the first
    /// one with the ring (the path Tab takes), or runs the form's `on_submit`
    /// when none is missing. A host that dispatches clicks through the widget
    /// API directly gets this at the start of its next frame instead.
    /// Returns `true` if anything changed.
    pub(crate) fn run_pending_submit(&mut self) -> bool {
        let Some(form) = schnellui::widgets::take_pending_submit(&self.widgets) else {
            return false;
        };
        if self.scene.node(form).is_none() {
            return false;
        }
        match schnellui::widgets::submit_form(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            form,
        ) {
            schnellui::widgets::SubmitOutcome::Submitted => true,
            schnellui::widgets::SubmitOutcome::Blocked { first } => {
                self.focus(Some(first));
                true
            }
        }
    }

    /// Resolves the deepest interactive widget at a logical point.
    pub fn hit_test(&self, point: scene::Point) -> Option<scene::WidgetId> {
        schnellui::widgets::hit_test(&self.widgets, &self.scene, point)
    }

    /// Dispatches a scroll delta to a known retained viewport. This is the
    /// allocation-sensitive direct path for virtualized hosts that already know
    /// their target; it mutates only the scroll property and a11y value, never
    /// layout (SOUL §3.2, §4.1).
    pub fn dispatch_scroll(&mut self, id: scene::WidgetId, delta_y: f32) -> bool {
        schnellui::widgets::dispatch_scroll(&self.widgets, &mut self.scene, id, delta_y)
    }

    /// Resolves the innermost clipped scroll viewport at `point` and dispatches one
    /// wheel delta. If that viewport is at its requested edge, the delta bubbles to
    /// a scroll ancestor. Native hosts use the same route; this headless seam keeps
    /// routing measurable without a window-system event loop.
    pub fn dispatch_wheel_at(&mut self, point: scene::Point, delta_y: f32) -> bool {
        schnellui::widgets::dispatch_wheel_at(&self.widgets, &mut self.scene, point, delta_y)
    }

    /// Returns the next trailing scroll-callback deadline for a native host's wake
    /// schedule. `None` means no debounced scroll notification is pending.
    pub fn next_scroll_callback_deadline(&self) -> Option<Instant> {
        schnellui::widgets::next_scroll_callback_deadline(&self.widgets)
    }

    /// Fires every trailing scroll callback due at `now`. The callback registry is
    /// never borrowed across user code, and the retained callback is moved out then
    /// restored without a per-fire allocation.
    pub fn fire_due_scroll_callbacks_at(&mut self, now: Instant) -> bool {
        schnellui::widgets::fire_due_scroll_callbacks(&self.widgets, now)
    }

    /// Returns the semantic pointer cursor for a logical window position.
    ///
    /// This is window-system independent and therefore usable by custom hosts
    /// and headless interaction tests as well as [`App::run_windowed`].
    pub fn cursor_at(&self, point: scene::Point) -> widgets::CursorIcon {
        let hit = std::cell::OnceCell::new();
        let resolve = || *hit.get_or_init(|| self.pointer_hit_at(point));
        let built_in =
            schnellui::widgets::cursor_at_with(&self.widgets, &self.scene, point, resolve);
        if built_in != widgets::CursorIcon::Default {
            return built_in;
        }
        let Some(hit) = resolve() else {
            return built_in;
        };
        if let Some(binding) = self
            .cursor_bindings
            .iter()
            .rev()
            .find(|binding| schnellui::widgets::is_in_subtree(&self.scene, hit, binding.widget))
        {
            return (binding.provider)();
        }
        if self.named_cursor_bindings.is_empty() {
            return built_in;
        }
        // The nearest named ancestor of the hit picks the provider.
        let mut current = Some(hit);
        while let Some(id) = current {
            let binding = self.scene.a11y(id).and_then(|a11y| {
                self.named_cursor_bindings.iter().find(|binding| {
                    binding.role == a11y.role
                        && binding
                            .name
                            .as_deref()
                            .is_none_or(|expected| a11y.name.as_deref() == Some(expected))
                })
            });
            if let Some(binding) = binding {
                return (binding.provider)();
            }
            current = self.scene.node(id).and_then(|node| node.parent);
        }
        built_in
    }

    /// Updates proximity-revealed controls for a logical pointer position.
    /// Returns `true` when their paint changed and a redraw is needed.
    pub fn update_pointer_proximity(&mut self, point: scene::Point) -> bool {
        self.update_pointer(point, true)
    }

    /// Brings hover up to date with the resting pointer after layout moved
    /// content under it. Shown tooltips follow their control; none appears.
    pub(crate) fn refresh_resting_hover(&mut self) -> bool {
        match self.pointer_hit.get().map(|hit| hit.point) {
            Some(point) => self.update_pointer(point, false),
            None => false,
        }
    }

    fn update_pointer(&mut self, point: scene::Point, new_tooltips: bool) -> bool {
        let hit = schnellui::widgets::hit_test(&self.widgets, &self.scene, point);
        // A pointer that has not moved since the keyboard took over lights
        // nothing; the first move hands hover back to it.
        let held = match self.hover_hold.get() {
            Some(rest) if rest == point => true,
            Some(_) => {
                self.hover_hold.set(None);
                false
            }
            None => false,
        };
        let hit_for_hover = if held { None } else { hit };
        let changed = if new_tooltips {
            schnellui::widgets::update_pointer_proximity_held(
                &self.widgets,
                &mut self.scene,
                point,
                hit_for_hover,
                held,
            )
        } else {
            schnellui::widgets::refresh_pointer_hover(
                &self.widgets,
                &mut self.scene,
                point,
                hit_for_hover,
                held,
            )
        };
        let changed = changed
            | schnellui::widgets::hover_splitter(&self.widgets, &mut self.scene, hit_for_hover)
            | self.follow_pointer_in_menu(hit_for_hover);
        // Hover decoration is paint-only, so the hit still stands afterwards.
        // Remember it with the scene state it is valid for; `cursor_at` for the
        // same pointer position then skips a second walk.
        self.pointer_hit.set(Some(PointerHit {
            point,
            key: self.scene.render_key(),
            paint_epoch: self.scene.paint_epoch(),
            hit,
        }));
        changed
    }

    /// The words of the hover tooltip on `id`, if it has one.
    pub fn tooltip_label(&self, id: scene::WidgetId) -> Option<String> {
        schnellui::widgets::hover_tooltip_label(&self.widgets, id)
    }

    /// Takes hover away from the resting pointer while the keyboard moves a
    /// highlight, as native lists do: a row the pointer happens to rest on no
    /// longer competes with the row the keys picked. Hover comes back when
    /// the pointer moves. Hosts call this for navigation keys (arrows, Page
    /// Up and Down, Home, End, Tab). Returns whether paint changed.
    pub fn hold_pointer_hover(&mut self) -> bool {
        let Some(rest) = self.pointer_hit.get().map(|hit| hit.point) else {
            return false;
        };
        self.hover_hold.set(Some(rest));
        let tooltips = schnellui::widgets::hide_hover_tooltips(&self.widgets, &mut self.scene);
        schnellui::widgets::strip_hover_decoration(&self.widgets, &mut self.scene) | tooltips
    }

    /// The hit at `point`, reused from the last pointer update when nothing it
    /// depends on has changed since.
    fn pointer_hit_at(&self, point: scene::Point) -> Option<scene::WidgetId> {
        if let Some(cached) = self.pointer_hit.get() {
            if cached.point == point
                && cached.key == self.scene.render_key()
                && cached.paint_epoch == self.scene.paint_epoch()
            {
                return cached.hit;
            }
        }
        schnellui::widgets::hit_test(&self.widgets, &self.scene, point)
    }

    /// Captures or pages an optional scrollbar at `point`.
    pub fn begin_scrollbar_pointer(&mut self, point: scene::Point) -> bool {
        schnellui::widgets::begin_scrollbar_pointer(&self.widgets, &mut self.scene, point)
    }

    /// Drags the currently captured scrollbar thumb.
    pub fn update_scrollbar_pointer(&mut self, point: scene::Point) -> bool {
        schnellui::widgets::update_scrollbar_pointer(&self.widgets, &mut self.scene, point)
    }

    /// Releases a captured scrollbar thumb.
    pub fn end_scrollbar_pointer(&mut self) -> bool {
        schnellui::widgets::end_scrollbar_pointer(&self.widgets)
    }

    /// Whether a scrollbar thumb currently owns the pointer stream.
    pub fn scrollbar_pointer_active(&self) -> bool {
        schnellui::widgets::scrollbar_pointer_active(&self.widgets)
    }

    /// Updates opt-in pointer-edge scrolling for custom hosts.
    pub fn update_edge_auto_scroll(&mut self, point: scene::Point, held: bool) -> bool {
        schnellui::widgets::update_edge_auto_scroll(&self.widgets, &self.scene, point, held)
    }

    /// Lets a finger at `point` take hold of the viewport a pan by `delta` moves,
    /// inside `within` when given. `false` when nothing there scrolls.
    pub(crate) fn hold_touch_scroll(
        &mut self,
        point: scene::Point,
        delta: f32,
        within: Option<scene::WidgetId>,
    ) -> bool {
        let target = schnellui::widgets::touch_scroll_target(
            &self.widgets,
            &self.scene,
            point,
            delta,
            within,
        );
        if let Some(id) = target {
            schnellui::widgets::hold_touch_scroll(&self.widgets, id);
        }
        target.is_some()
    }

    /// Moves the viewport the finger holds by `delta`. Returns whether it moved.
    pub(crate) fn pan_touch_scroll(&mut self, delta: f32) -> bool {
        schnellui::widgets::touch_scroll(&self.widgets).is_some_and(|touch| {
            schnellui::widgets::dispatch_scroll(&self.widgets, &mut self.scene, touch.id, delta)
        })
    }

    /// Stops a fling, as touching or clicking the moving content does. Returns
    /// whether one was running.
    pub(crate) fn stop_touch_scroll(&mut self) -> bool {
        schnellui::widgets::stop_touch_scroll(&self.widgets)
    }

    /// Ends a content drag, or a press on a drag source, with neither a drop
    /// nor a click.
    pub(crate) fn abort_drag(&mut self) -> bool {
        schnellui::widgets::abort_drag(&self.widgets, &mut self.scene)
    }

    /// Applies or clears the theme's active/pressed interaction state without
    /// remounting widgets or changing GPU pipeline state.
    pub fn set_active_interaction(&mut self, target: Option<scene::WidgetId>) -> bool {
        schnellui::widgets::set_active_interaction(&self.widgets, &mut self.scene, target)
    }

    /// Captures a press on a configured content drag source. The source still
    /// behaves like a normal click unless pointer movement crosses the drag
    /// threshold.
    pub fn begin_drag(&mut self, point: scene::Point) -> bool {
        schnellui::widgets::begin_drag(&self.widgets, &self.scene, point)
    }

    /// Advances a captured content drag and its visible drop-target preview.
    pub fn update_drag(&mut self, point: scene::Point) -> bool {
        schnellui::widgets::update_drag(&self.widgets, &mut self.scene, point)
    }

    /// Whether a press on a drag source waits to become a drag or is one.
    pub fn content_drag_pending(&self) -> bool {
        schnellui::widgets::content_drag_source(&self.widgets).is_some()
    }

    /// Releases a possible/active content drag.
    pub fn end_drag(&mut self, point: scene::Point) -> widgets::DragRelease {
        schnellui::widgets::end_drag(&self.widgets, &mut self.scene, point)
    }

    /// Cancels a content drag that has started moving, as Escape does. The
    /// release that follows drops nothing and clicks nothing.
    pub fn cancel_drag(&mut self) -> bool {
        schnellui::widgets::cancel_drag(&self.widgets, &mut self.scene)
    }

    /// Captures a pointer press on movable dialog title chrome or an enabled
    /// resize handle.
    pub fn begin_dialog_pointer(&mut self, point: scene::Point) -> bool {
        schnellui::widgets::foreground_dialog_at(&self.widgets, &mut self.scene, point);
        schnellui::widgets::begin_dialog_pointer(&self.widgets, &self.scene, point)
    }

    /// Moves or resizes the currently captured dialog. Geometry is updated in
    /// the retained layout style and resolved on the next frame.
    pub fn update_dialog_pointer(&mut self, point: scene::Point) -> bool {
        let changed = schnellui::widgets::update_dialog_pointer(
            &self.widgets,
            &self.scene,
            &mut self.layout,
            point,
        );
        if changed {
            self.laid_out = false;
        }
        changed
    }

    /// Releases a title-bar/resize-handle pointer capture.
    pub fn end_dialog_pointer(&mut self) -> bool {
        schnellui::widgets::end_dialog_pointer(&self.widgets)
    }

    /// Replaces a text input's whole value — the inbound AccessKit `SetValue`
    /// path (SOUL §6.3): same repaint, accessible-value update, and `on_input`
    /// as typing. Returns `true` if the value changed.
    pub fn set_text_value(&mut self, id: scene::WidgetId, value: &str) -> bool {
        let changed = schnellui::widgets::set_text_value(
            &self.widgets,
            &mut self.scene,
            &mut self.text,
            &mut self.atlas,
            id,
            value,
        );
        if changed {
            self.refresh_combobox_filter(id);
        }
        changed
    }
}

/// A step within a roving group.
#[derive(Clone, Copy)]
enum RovingStep {
    By(i32),
    First,
    Last,
}

/// How many levels up from a button its `List` may stand for the button to be one of the
/// list's rows. A file card's Save in a chat row sits about sixteen levels down: below
/// that it fell out of the arrow walk and became a Tab stop of its own.
const ROVING_LIST_DEPTH: usize = 20;

/// The group a focusable member belongs to, for widgets that share one Tab
/// stop: tabs in a tab list, radios in a row, items in a list, rows in a
/// table. `None` for every other widget.
pub(crate) fn roving_group(scene: &scene::Scene, id: scene::WidgetId) -> Option<scene::WidgetId> {
    let kind = scene.node(id)?.kind;
    let parent = scene.node(id)?.parent?;
    match kind {
        WidgetKind::Radio
        | WidgetKind::ListItem
        | WidgetKind::TableRow
        | WidgetKind::DropdownOption => Some(parent),
        WidgetKind::Tab => {
            // A closable tab sits in a wrapper row inside the tab list; a
            // grouped list's rows sit in several levels of group and branch
            // columns, all one roving group.
            let mut ancestor = Some(parent);
            while let Some(node) = ancestor {
                if scene
                    .a11y(node)
                    .is_some_and(|a| a11y::Role::from_u16(a.role) == a11y::Role::TabList)
                {
                    return Some(node);
                }
                ancestor = scene.node(node).and_then(|n| n.parent);
            }
            Some(parent)
        }
        // Rows in a `List` (a settings nav, say) are one Tab stop too, even
        // when they sit in a few levels of rows that indent them, or in the
        // rows a virtual list mounts and the themes and stacks they wear.
        WidgetKind::Button => {
            let mut ancestor = Some(parent);
            for _ in 0..ROVING_LIST_DEPTH {
                let node = ancestor?;
                if scene.node(node)?.kind == WidgetKind::List {
                    return Some(node);
                }
                ancestor = scene.node(node).and_then(|n| n.parent);
            }
            None
        }
        _ => None,
    }
}

fn roving_members<'a>(
    scene: &'a scene::Scene,
    order: &'a [scene::WidgetId],
    group: scene::WidgetId,
) -> impl Iterator<Item = scene::WidgetId> + 'a {
    order
        .iter()
        .copied()
        .filter(move |&id| roving_group(scene, id) == Some(group))
}

/// Where Tab enters a group: its selected or checked member, else its first
/// member in full view, else its first. A long scrolled list, a timeline say,
/// is entered where the user is reading, not scrolled back to its top.
pub(crate) fn roving_entry(
    scene: &scene::Scene,
    order: &[scene::WidgetId],
    group: scene::WidgetId,
) -> Option<scene::WidgetId> {
    let chosen = roving_members(scene, order, group).find(|&id| {
        scene.a11y(id).is_some_and(|a| {
            let state = a11y::StateFlags(a.state);
            state.contains(a11y::StateFlags::SELECTED) || state.contains(a11y::StateFlags::CHECKED)
        })
    });
    chosen
        .or_else(|| roving_members(scene, order, group).find(|&id| in_full_view(scene, id)))
        .or_else(|| roving_members(scene, order, group).next())
}

/// Whether no enclosing viewport cuts any of `id` off. Focusing it scrolls no
/// more than the air a reveal keeps around a ring.
fn in_full_view(scene: &scene::Scene, id: scene::WidgetId) -> bool {
    let Some(layout) = scene.layout(id) else {
        return false;
    };
    let (offset, clip) = scene.composite_context(id);
    let rect = scene::Rect::new(
        layout.rect.x + offset.x,
        layout.rect.y + offset.y,
        layout.rect.width,
        layout.rect.height,
    );
    let shown = rect.intersect(&clip);
    !rect.is_empty() && shown.width >= rect.width - 0.5 && shown.height >= rect.height - 0.5
}

/// The member an arrow key moves focus to, wrapping at the ends.
fn roving_target(
    scene: &scene::Scene,
    id: scene::WidgetId,
    step: RovingStep,
) -> Option<scene::WidgetId> {
    let group = roving_group(scene, id)?;
    schnellui::a11y::with_tab_order(scene, |order| {
        let members: Vec<_> = roving_members(scene, order, group).collect();
        let position = members.iter().position(|&m| m == id)?;
        let len = members.len() as i32;
        let index = match step {
            RovingStep::By(delta) => (position as i32 + delta).rem_euclid(len),
            RovingStep::First => 0,
            RovingStep::Last => len - 1,
        };
        members.get(index as usize).copied().filter(|&m| m != id)
    })
}
