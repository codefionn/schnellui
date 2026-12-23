use super::*;

pub fn has_floating_label_animations(runtime: &crate::widgets::Runtime) -> bool {
    runtime.with(|rt| {
        let rt = rt.borrow();
        rt.edit_ids.iter().any(|&id| {
            rt.edits.get(id).is_some_and(|edit| {
                !edit.placeholder.is_empty()
                    && (edit.label_progress - edit.label_target).abs() > f32::EPSILON
            })
        })
    })
}

fn advance_floating_labels(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    animated: bool,
) -> bool {
    let now = crate::widgets::now(runtime);
    let changed: SmallVec<[WidgetId; 8]> = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let mut changed = SmallVec::new();
        let rt = &mut *rt;
        // Progress follows elapsed time, so a transition lasts the same at any
        // frame rate. The tick that starts a transition advances one nominal
        // frame so the label visibly reacts on the input's own frame.
        let step = match rt.label_clock {
            Some(last) => {
                now.saturating_duration_since(last).as_secs_f32() * 1000.0
                    / FLOAT_LABEL_ANIMATION_MS
            }
            None => FLOAT_LABEL_FRAME_MS / FLOAT_LABEL_ANIMATION_MS,
        };
        for &id in &rt.edit_ids {
            let Some(edit) = rt.edits.get_mut(id) else {
                continue;
            };
            if edit.placeholder.is_empty() || scene.node(id).is_none() {
                continue;
            }
            let delta = edit.label_target - edit.label_progress;
            if delta.abs() <= f32::EPSILON {
                continue;
            }
            edit.label_progress = if animated && delta.abs() > step {
                edit.label_progress + step.copysign(delta)
            } else {
                edit.label_target
            };
            changed.push(id);
        }
        rt.label_clock = (animated && !changed.is_empty()).then_some(now);
        changed
    });
    for &id in &changed {
        emit_text_input_paint(runtime, scene, shaper, atlas, id);
        scene.mark_dirty(id, DirtyFlags::PAINT);
    }
    !changed.is_empty()
}

/// Advances active floating-label transitions by one display frame.
pub fn tick_floating_labels(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
) -> bool {
    advance_floating_labels(runtime, scene, shaper, atlas, true)
}

/// Snaps active floating labels to their target state for reduced-motion hosts.
pub fn finish_floating_label_animations(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
) -> bool {
    advance_floating_labels(runtime, scene, shaper, atlas, false)
}

// ---------------------------------------------------------------------------
// dispatch (the single inbound path — pointer, keyboard, AccessKit; SOUL §6.3)
// ---------------------------------------------------------------------------

fn is_text_input(scene: &Scene, id: WidgetId) -> bool {
    matches!(scene.node(id), Some(n) if n.kind == WidgetKind::TextInput)
}

/// Any editable text kind — the dispatchers below fan out on this (SOUL §6.3:
/// one inbound path; `TextInput` edits here, `TextArea` in [`crate::widgets::text_area`]).
fn editable_kind(scene: &Scene, id: WidgetId) -> Option<WidgetKind> {
    match scene.node(id) {
        Some(n) if n.kind == WidgetKind::TextInput || n.kind == WidgetKind::TextArea => {
            Some(n.kind)
        }
        _ => None,
    }
}

fn is_disabled(scene: &Scene, id: WidgetId) -> bool {
    scene
        .a11y(id)
        .map(|a| StateFlags(a.state).contains(StateFlags::DISABLED))
        .unwrap_or(false)
}

/// Fires the widget's `on_input` with the new value, taken out of the registry
/// before it runs so user code never executes under the registry borrow (§3.1).
/// Shared with [`text_area`](crate::widgets::text_area)'s commit path (SOUL §6.3).
pub(crate) fn fire_on_input(runtime: &crate::widgets::Runtime, id: WidgetId, value: &str) {
    let cb = runtime.with(|rt| {
        rt.borrow_mut()
            .handlers
            .get_mut(id)
            .and_then(|h| h.input.take())
    });
    if let Some(mut cb) = cb {
        cb(value);
        runtime.with(|rt| {
            if let Some(h) = rt.borrow_mut().handlers.get_mut(id) {
                h.input = Some(cb);
            }
        });
    }
}

/// Clones the current retained value of a single-line editor.
///
/// Selection widgets use this after an edit callback returns so filtering is
/// based on the locally painted value even when the controlled host deliberately
/// postpones a structural rebuild.
pub(crate) fn edit_value(runtime: &crate::widgets::Runtime, id: WidgetId) -> Option<String> {
    runtime.with(|rt| rt.borrow().edits.get(id).map(|state| state.value.clone()))
}

/// Re-emits `id`'s paint and flags the channels a `Change` touched. For a `Text`
/// change also updates the accessible value and fires `on_input` (SOUL §6.2/§6.3).
fn commit_change(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    change: Change,
) -> bool {
    match change {
        Change::None => false,
        Change::Caret => {
            runtime.with(|rt| {
                if let Some(e) = rt.borrow_mut().edits.get_mut(id) {
                    e.history.seal();
                }
            });
            emit_text_input_paint(runtime, scene, shaper, atlas, id);
            scene.mark_dirty(id, DirtyFlags::PAINT);
            true
        }
        Change::Text => {
            // A drag remembers where its press landed as offsets into the old
            // value. Typing under a held button rewrites those offsets, so the
            // rest of the drag extends from the edited selection instead.
            let value = runtime.with(|rt| {
                rt.borrow_mut().edits.get_mut(id).map(|e| {
                    e.pointer_origin = None;
                    (e.value.clone(), e.password)
                })
            });
            let Some((value, password)) = value else {
                return false;
            };
            scene.set_a11y_value(id, Some(display_value(&value, password)));
            if !value.is_empty() {
                let _ = crate::widgets::clear_invalid_on_value(scene, id);
            }
            emit_text_input_paint(runtime, scene, shaper, atlas, id);
            scene.mark_dirty(id, DirtyFlags::PAINT);
            fire_on_input(runtime, id, &value);
            true
        }
    }
}

/// Moves keyboard focus to `target` (or clears it with `None`), enforcing
/// **exclusivity** via the a11y [`StateFlags::FOCUSED`] bit — the same bit
/// [`focused`](schnellui::a11y::focused) and the AccessKit tree read (SOUL §6.2).
/// Only a live, non-disabled node advertising the `Focus` action can take focus;
/// anything else clears it. A focused/blurred text input is repainted in place
/// (focus ring + caret). Returns `true` if focus actually moved.
pub fn dispatch_focus(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    target: Option<WidgetId>,
) -> bool {
    dispatch_focus_with_indicator(runtime, scene, shaper, atlas, target, true)
}

/// Pointer-flavoured focus, mirroring the browser's `:focus-visible` heuristic:
/// focus still moves semantically, but ordinary controls do not receive the
/// keyboard focus ring. Editables do receive the outline and continue to paint
/// their focused border and caret because pointer placement immediately starts
/// an editing interaction.
pub fn dispatch_pointer_focus(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    target: Option<WidgetId>,
) -> bool {
    dispatch_focus_with_indicator(runtime, scene, shaper, atlas, target, false)
}

fn dispatch_focus_with_indicator(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    target: Option<WidgetId>,
    show_indicator: bool,
) -> bool {
    let old = schnellui::a11y::focused(scene);
    let guarded_target = if let Some(panel) = crate::widgets::dialog::active_modal_panel(scene) {
        match target {
            Some(target)
                if crate::widgets::dialog::is_in_subtree(scene, target, panel)
                    || crate::widgets::in_spotlight(scene, target) =>
            {
                Some(target)
            }
            // Pointer presses on the modal scrim and programmatic attempts to
            // focus the obscured application keep focus inside the dialog.
            _ => old
                .filter(|old| crate::widgets::dialog::is_in_subtree(scene, *old, panel))
                .or_else(|| {
                    schnellui::a11y::tab_order(scene)
                        .into_iter()
                        .find(|id| crate::widgets::dialog::is_in_subtree(scene, *id, panel))
                }),
        }
    } else {
        target
    };
    let new = guarded_target.filter(|&t| {
        scene.node(t).is_some()
            && !is_disabled(scene, t)
            && scene
                .a11y(t)
                .map(|a| ActionFlags(a.actions).contains(ActionFlags::FOCUS))
                .unwrap_or(false)
    });
    // Focus landing anywhere ends the "nothing focused, start here" state.
    if new.is_some() {
        crate::widgets::set_nav_start(runtime, None);
    }
    let indicator_visible = show_indicator
        || new.is_some_and(|id| {
            matches!(
                scene.node(id).map(|node| node.kind),
                Some(WidgetKind::TextInput | WidgetKind::TextArea)
            )
        });
    if old == new {
        return new
            .map(|id| crate::widgets::set_focus_ring_visible(runtime, scene, id, indicator_visible))
            .unwrap_or(false);
    }
    if let Some(o) = old {
        let state = scene.a11y(o).map_or(0, |a| a.state) & !StateFlags::FOCUSED.0;
        scene.set_a11y_state(o, state);
        // Focus leaving ends a composition; the repaint below shows it gone.
        // An area grows or shrinks back to the rows of its real text.
        if drop_preedit_state(runtime, scene, o)
            && editable_kind(scene, o) == Some(WidgetKind::TextArea)
        {
            crate::widgets::text_area::repaint_composed_area(runtime, scene, shaper, atlas, o);
        } else {
            repaint_editable(runtime, scene, shaper, atlas, o);
        }
        crate::widgets::remove_focus_ring(runtime, scene, o);
    }
    if let Some(n) = new {
        if !show_indicator && is_text_input(scene, n) {
            runtime.with(|rt| {
                if let Some(e) = rt.borrow_mut().edits.get_mut(n) {
                    e.hold_scroll = true;
                }
            });
        }
        let state = scene.a11y(n).map_or(0, |a| a.state) | StateFlags::FOCUSED.0;
        scene.set_a11y_state(n, state);
        repaint_editable(runtime, scene, shaper, atlas, n);
        // The generic ring follows browser `:focus-visible`: keyboard,
        // assistive, and programmatic focus show it. Pointer focus shows it only
        // for editables, which browsers treat as keyboard-input controls.
        crate::widgets::set_focus_ring_visible(runtime, scene, n, indicator_visible);
    }
    crate::widgets::report_focus_within(runtime, scene);
    true
}

/// Re-emits a focused/blurred editable's paint in place (focus ring + caret),
/// fanning out on the editable kind (SOUL §6.3). Non-editables are untouched.
fn repaint_editable(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
) {
    match editable_kind(scene, id) {
        Some(WidgetKind::TextInput) => {
            emit_text_input_paint(runtime, scene, shaper, atlas, id);
            scene.mark_dirty(id, DirtyFlags::PAINT);
        }
        Some(WidgetKind::TextArea) => {
            crate::widgets::text_area::emit_text_area_paint(runtime, scene, shaper, atlas, id);
            scene.mark_dirty(id, DirtyFlags::PAINT);
        }
        _ => {}
    }
}

/// Routes one editing key to a text input — the identical mutation an inbound
/// AccessKit `SetValue` ultimately shares (SOUL §6.3). Mutates the edit state,
/// re-emits paint in place, updates the accessible value, and fires `on_input`
/// on a value change. Returns `true` if anything changed (⇒ redraw).
pub fn dispatch_edit_key(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    key: EditKey,
) -> bool {
    dispatch_edit_key_as(runtime, scene, shaper, atlas, id, key, None)
}

/// [`dispatch_edit_key`] with the undo-history kind of an `Insert` spelled
/// out: a paste is one step of its own, never part of a typed run.
fn dispatch_edit_key_as(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    key: EditKey,
    kind: Option<EditKind>,
) -> bool {
    // A multi-line area routes to its own edit state (same key set, SOUL §6.3).
    if matches!(editable_kind(scene, id), Some(WidgetKind::TextArea)) {
        return crate::widgets::text_area::dispatch_area_key(
            runtime, scene, shaper, atlas, id, key, kind,
        );
    }
    if !is_text_input(scene, id) || is_disabled(scene, id) {
        return false;
    }
    // Any key that reaches the field ends the composition first, so it acts
    // on the real value. The commit itself arrives as an insert.
    let ended = drop_input_preedit(runtime, id);
    let change = runtime.with(|rt| {
        rt.borrow_mut()
            .edits
            .get_mut(id)
            .map(|e| {
                let change = e.apply(&key, kind, shaper);
                if change == Change::Caret
                    && !matches!(key, EditKey::Left { .. } | EditKey::Right { .. })
                {
                    e.affinity = Affinity::default();
                }
                change
            })
            .unwrap_or(Change::None)
    });
    let change = if ended && change == Change::None {
        Change::Caret
    } else {
        change
    };
    let committed = commit_change(runtime, scene, shaper, atlas, id, change);
    // The field stays put when text changes, but the viewports around it may
    // have been scrolled away from the caret.
    crate::widgets::reveal_widget(runtime, scene, shaper, id) | committed
}

/// Returns the currently selected text for an editable, if it has a non-empty
/// selection. Additional selections are returned in document order separated
/// by newlines, matching common desktop editor clipboard behavior.
pub fn selected_text(
    runtime: &crate::widgets::Runtime,
    scene: &Scene,
    id: WidgetId,
) -> Option<String> {
    match editable_kind(scene, id) {
        Some(WidgetKind::TextArea) if !is_disabled(scene, id) => {
            crate::widgets::text_area::selected_area_text(runtime, id)
        }
        Some(WidgetKind::TextInput) if !is_disabled(scene, id) => runtime.with(|rt| {
            let rt = rt.borrow();
            // A password never leaves its field: copy and cut take nothing
            // from it, as in a browser.
            let state = rt.edits.get(id).filter(|state| !state.password)?;
            selection_text(&state.value, state.caret, state.anchor, &state.secondary)
        }),
        _ => None,
    }
}

/// Where the caret of a text input or text area is: byte offsets into its
/// value. `anchor` is the other end of the selection, and equals `caret`
/// when nothing is selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextCaret {
    pub caret: usize,
    pub anchor: usize,
}

impl TextCaret {
    /// The selected bytes, start before end. Empty when nothing is selected.
    pub fn range(self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
}

/// Reads the caret of the text input or text area `id`, focused or not.
/// While an input method composes, this is where the caret was before the
/// composition. `None` for anything that is not an editable.
pub fn text_caret(
    runtime: &crate::widgets::Runtime,
    scene: &Scene,
    id: WidgetId,
) -> Option<TextCaret> {
    match editable_kind(scene, id) {
        Some(WidgetKind::TextArea) => crate::widgets::text_area::area_caret(runtime, id),
        Some(WidgetKind::TextInput) => runtime.with(|rt| {
            let rt = rt.borrow();
            let state = rt.edits.get(id)?;
            Some(TextCaret {
                caret: state.caret,
                anchor: state.anchor,
            })
        }),
        _ => None,
    }
}

/// Inserts `text` at the caret of the text input or text area `id`,
/// replacing its selection, and leaves the caret after the inserted text.
/// The editable need not have the focus. It is one undo step and fires
/// `on_input`, as typing does. Line breaks are treated as a paste treats
/// them. Returns false for a read-only or disabled editable.
pub fn insert_text(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    text: &str,
) -> bool {
    dispatch_paste(runtime, scene, shaper, atlas, id, text)
}

/// Deletes only the active selection(s). A collapsed caret is a no-op.
pub fn delete_text_selection(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
) -> bool {
    dispatch_edit_key(runtime, scene, shaper, atlas, id, EditKey::Insert(""))
}

/// Inserts clipboard text into an editable. Single-line fields strip line
/// breaks; text areas normalize all platform line endings to `\n`.
pub fn dispatch_paste(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    text: &str,
) -> bool {
    match editable_kind(scene, id) {
        Some(WidgetKind::TextInput) => {
            let normalized;
            let text = if text.contains(['\r', '\n']) {
                normalized = text
                    .chars()
                    .filter(|character| !matches!(character, '\r' | '\n'))
                    .collect::<String>();
                normalized.as_str()
            } else {
                text
            };
            dispatch_edit_key_as(
                runtime,
                scene,
                shaper,
                atlas,
                id,
                EditKey::Insert(text),
                Some(EditKind::Other),
            )
        }
        Some(WidgetKind::TextArea) => {
            let normalized;
            let text = if text.contains('\r') {
                normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                normalized.as_str()
            } else {
                text
            };
            dispatch_edit_key_as(
                runtime,
                scene,
                shaper,
                atlas,
                id,
                EditKey::Insert(text),
                Some(EditKind::Other),
            )
        }
        _ => false,
    }
}

/// Places the caret from a pointer position on a text input (press), or extends
/// the selection to it (`extend` — a drag, or a shift-click). `p` is the pointer
/// in **logical** window coordinates, the same space [`hit_test`](crate::widgets::hit_test)
/// uses. Returns `true` if the caret/selection moved (⇒ redraw).
pub fn dispatch_text_pointer(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    p: Point,
    extend: bool,
) -> bool {
    dispatch_text_pointer_action(
        runtime,
        scene,
        shaper,
        atlas,
        id,
        p,
        TextPointerAction::Place { extend },
    )
}

/// Applies a semantic pointer-selection action to a `TextInput` or `TextArea`.
/// This is the headless/testable path used by window hosts for single, double,
/// and triple presses plus their drag continuation.
pub fn dispatch_text_pointer_action(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    p: Point,
    action: TextPointerAction,
) -> bool {
    // A multi-line area maps the pointer to (row, column) itself (SOUL §6.3).
    if matches!(editable_kind(scene, id), Some(WidgetKind::TextArea)) {
        return crate::widgets::text_area::dispatch_area_pointer(
            runtime, scene, shaper, atlas, id, p, action,
        );
    }
    if !is_text_input(scene, id) || is_disabled(scene, id) {
        return false;
    }
    let ended = drop_input_preedit(runtime, id);
    let Some((value, size_px, scale, password, scroll_x)) = runtime.with(|rt| {
        let rt = rt.borrow();
        rt.edits
            .get(id)
            .map(|e| (e.value.clone(), e.size_px, e.scale, e.password, e.scroll_x))
    }) else {
        return false;
    };
    let Some(rect) = scene.layout(id).map(|b| b.rect).filter(|r| !r.is_empty()) else {
        return false;
    };
    // `p` is in window space; the layout rect is in content space.
    let rect = Rect::new(
        rect.x + scene.composited_offset(id).x,
        rect.y,
        rect.width,
        rect.height,
    );
    let shown_value = display_value(&value, password);
    let shaped = input_layout(shaper, &shown_value, phys_size_px(size_px, scale));
    // pointer → inline offset in the scrolled value (logical → physical),
    // clamped left of the text. A drag past either edge lands on a hidden
    // glyph and the repaint scrolls it into view.
    let x_phys = (p.x - rect.x - input_pads(runtime, id).0 + scroll_x).max(0.0) * norm_scale(scale);
    let (stop, hit) = shaped.hit(0, x_phys);
    let caret_idx = ceil_grapheme(
        &value,
        value_byte_for_display_byte(&value, stop.byte, password),
    );
    let hit_idx = value_byte_for_display_byte(&value, hit, password);
    let change = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let Some(e) = rt.edits.get_mut(id) else {
            return Change::None;
        };
        let moved = e.affinity.set(
            CaretStop {
                byte: caret_idx,
                upstream: shaped.has_rtl && stop.upstream,
            },
            action == TextPointerAction::AddCaret,
        );
        if action == TextPointerAction::AddCaret {
            e.pointer_origin = None;
            return toggle_additional_caret(
                &mut e.caret,
                &mut e.anchor,
                &mut e.secondary,
                caret_idx,
            );
        }
        let before = (e.caret, e.anchor);
        let cleared_secondary = action != TextPointerAction::Drag && !e.secondary.is_empty();
        if action != TextPointerAction::Drag {
            e.secondary.clear();
        }
        let idx = pointer_selection_index(action, e.pointer_origin, caret_idx, hit_idx);
        (e.caret, e.anchor) = apply_pointer_selection(
            &e.value,
            e.anchor,
            &mut e.pointer_origin,
            idx,
            action,
            false,
        );
        if (e.caret, e.anchor) == before && !cleared_secondary && !moved {
            Change::None
        } else {
            Change::Caret
        }
    });
    let change = if ended && change == Change::None {
        Change::Caret
    } else {
        change
    };
    commit_change(runtime, scene, shaper, atlas, id, change)
}

/// Replaces a text input's whole value — the inbound AccessKit `SetValue` path
/// (SOUL §6.3): same paint re-emit, same a11y value update, same `on_input` as
/// typing. The caret parks at the end. Returns `true` if the value changed.
pub fn set_text_value(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    value: &str,
) -> bool {
    // A multi-line area replaces its value through its own state (SOUL §6.3).
    if matches!(editable_kind(scene, id), Some(WidgetKind::TextArea)) {
        return crate::widgets::text_area::dispatch_area_set_value(
            runtime, scene, shaper, atlas, id, value,
        );
    }
    if !is_text_input(scene, id) || is_disabled(scene, id) {
        return false;
    }
    let ended = drop_input_preedit(runtime, id);
    let change = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let Some(e) = rt.edits.get_mut(id) else {
            return Change::None;
        };
        if e.value == value {
            return Change::None;
        }
        e.value.clear();
        e.value.push_str(value);
        e.affinity = Affinity::default();
        e.caret = e.value.len();
        e.anchor = e.caret;
        e.secondary.clear();
        e.history.clear();
        Change::Text
    });
    let change = if ended && change == Change::None {
        Change::Caret
    } else {
        change
    };
    commit_change(runtime, scene, shaper, atlas, id, change)
}

/// Ends a text input's composition without repainting. `true` if one showed.
fn drop_input_preedit(runtime: &crate::widgets::Runtime, id: WidgetId) -> bool {
    runtime.with(|rt| {
        rt.borrow_mut().edits.get_mut(id).is_some_and(|e| {
            e.preedit_box = None;
            e.preedit.take().is_some()
        })
    })
}

/// Ends the composition `id` shows, whatever kind of field it is, leaving the
/// repaint to the caller.
fn drop_preedit_state(runtime: &crate::widgets::Runtime, scene: &Scene, id: WidgetId) -> bool {
    match editable_kind(scene, id) {
        Some(WidgetKind::TextInput) => drop_input_preedit(runtime, id),
        Some(WidgetKind::TextArea) => crate::widgets::text_area::drop_area_preedit(runtime, id),
        _ => false,
    }
}

/// Shows the input method's composition `text` in the focused editable `id`,
/// at its caret and over its selection, or ends it when `text` is empty. The
/// value, the accessible value, `on_input` and the undo history stay as they
/// are until a commit arrives. `cursor` is the input method's cursor as a byte
/// range of `text`. Returns `true` if the field's look changed.
pub fn dispatch_preedit(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    text: &str,
    cursor: Option<(usize, usize)>,
) -> bool {
    let Some(kind) = editable_kind(scene, id) else {
        return false;
    };
    let focused = scene
        .a11y(id)
        .is_some_and(|a| StateFlags(a.state).contains(StateFlags::FOCUSED));
    let preedit = clean_preedit(text, cursor);
    if is_disabled(scene, id) || (preedit.is_some() && !focused) {
        return false;
    }
    if kind == WidgetKind::TextArea {
        return crate::widgets::text_area::dispatch_area_preedit(
            runtime, scene, shaper, atlas, id, preedit,
        );
    }
    let changed = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let Some(e) = rt.edits.get_mut(id) else {
            return false;
        };
        if e.preedit == preedit {
            return false;
        }
        e.preedit = preedit;
        if e.preedit.is_none() {
            e.preedit_box = None;
        }
        true
    });
    if !changed {
        return false;
    }
    emit_text_input_paint(runtime, scene, shaper, atlas, id);
    scene.mark_dirty(id, DirtyFlags::PAINT);
    crate::widgets::reveal_widget(runtime, scene, shaper, id);
    true
}

/// Where the input method's candidate window belongs while `id` composes: the
/// box of the composition's cursor, in window space. `None` when it does not.
pub fn preedit_box(runtime: &crate::widgets::Runtime, scene: &Scene, id: WidgetId) -> Option<Rect> {
    let local = match editable_kind(scene, id)? {
        WidgetKind::TextInput => runtime.with(|rt| rt.borrow().edits.get(id)?.preedit_box),
        _ => crate::widgets::text_area::area_preedit_box(runtime, id),
    }?;
    let offset = scene.composited_offset(id);
    let field = scene.composited_rect(id);
    let shifted = Rect::new(
        local.x + offset.x,
        local.y + offset.y,
        local.width,
        local.height,
    );
    let inside = shifted.intersect(&field);
    Some(if inside.is_empty() { field } else { inside })
}
