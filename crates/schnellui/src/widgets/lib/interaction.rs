use super::*;

pub const FOCUS_RING_W: f32 = 2.0;
/// Gap between a free-standing control's edge and its outset focus ring, so
/// an accent-filled control and an accent ring never merge into one shape.
pub const FOCUS_RING_GAP: f32 = 2.0;
/// How far a toggle's hover halo reaches past the control.
pub const TOGGLE_HALO: f32 = 4.0;

/// Room a radio row's wash keeps before the dot and after the label's box.
pub const RADIO_ROW_PAD: f32 = 8.0;
/// One focus ring is a single [`Primitive::StrokeRect`].
pub const FOCUS_RING_PRIMS: usize = 1;
/// Width of the halo a focus ring wears on its far side from the control: a
/// line in white or black, whichever stands off the ring more, so the ring
/// reads on any ground (a dark rail, a picture, a fill in the accent's hue).
/// It is its own stroke, laid just before the ring's.
pub const FOCUS_HALO_W: f32 = 1.0;
/// Hover border width, chosen not to alias either focus-ring stroke.
pub const HOVER_BORDER_W: f32 = 1.5;
/// Pressed-state border, wider than hover and never equal to the focus ring.
pub const ACTIVE_BORDER_W: f32 = 2.5;
/// A link has no surface of its own to take a corner radius from.
const LINK_RING_RADIUS: f32 = 3.0;
/// How much further out than other rings the ring of a link-styled button
/// stands at its sides.
const LINK_BUTTON_RING_SIDE: f32 = 2.0;
/// The corner radius of a link-styled button's ring.
const LINK_BUTTON_RING_RADIUS: f32 = 6.0;

/// Whether `id` is a button with the link appearance: a word in a line.
fn link_button(runtime: &Runtime, scene: &Scene, id: WidgetId) -> bool {
    scene
        .node(id)
        .is_some_and(|node| node.kind == WidgetKind::Button)
        && runtime.with(|rt| rt.borrow().button_appearances.get(id).copied())
            == Some(crate::widgets::ButtonAppearance::Link)
}
/// One hover border is a single retained stroke.
pub const HOVER_BORDER_PRIMS: usize = 1;

/// Where `decoration`'s stroke starts in `pd`, if it is still there: one
/// stroked rect of its width, `border_tail` primitives before the end. A repaint that rewrote
/// the node's primitives fails this, and the stale record is then ignored
/// instead of eating unrelated paint.
fn stroke_start(pd: &PaintData, decoration: &AppliedInteraction) -> Option<usize> {
    let ring = pd
        .primitives
        .len()
        .checked_sub(decoration.border_tail + FOCUS_RING_PRIMS)?;
    let ring_ok = pd.primitives[ring..ring + FOCUS_RING_PRIMS]
        .iter()
        .all(|primitive| {
            matches!(primitive, Primitive::StrokeRect { width, .. } if *width == decoration.border_width)
        });
    if !ring_ok {
        return None;
    }
    if !decoration.halo {
        return Some(ring);
    }
    let start = ring.checked_sub(1)?;
    matches!(pd.primitives[start], Primitive::StrokeRect { width, .. } if width == FOCUS_HALO_W)
        .then_some(start)
}

/// How many primitives the stroke of `decoration` takes: the ring, and its
/// halo when it has one.
fn stroke_prims(decoration: &AppliedInteraction) -> usize {
    FOCUS_RING_PRIMS + usize::from(decoration.halo)
}

/// The halo of a focus ring in `ring`: white or black, whichever stands off it more.
fn focus_halo(ring: Color) -> Color {
    use crate::widgets::theme::contrast_ratio;
    if contrast_ratio(ring, Color::WHITE) >= contrast_ratio(ring, Color::BLACK) {
        Color::WHITE
    } else {
        Color::BLACK
    }
}

/// The tooltip of `id` whose primitives sit at the end of `id`'s own paint.
fn own_paint_tooltip(
    registry: &crate::widgets::WidgetRuntime,
    id: WidgetId,
) -> Option<&crate::widgets::HoverTooltipState> {
    registry
        .hover_tooltips
        .get(id)
        .filter(|tooltip| tooltip.node.is_none())
}

pub(crate) fn ordinary_primitive_end(runtime: &Runtime, id: WidgetId, pd: &PaintData) -> usize {
    runtime.with(|runtime| {
        let runtime = runtime.borrow();
        if runtime.tooltip_nodes.contains_key(id) {
            return 0;
        }
        // A floating tooltip leaves its host's paint to the host.
        if let Some(tooltip) = own_paint_tooltip(&runtime, id) {
            return tooltip.base_primitive_end.min(pd.primitives.len());
        }

        // Decorations stroke the end of their owner's primitives; the ordinary
        // paint stops where the earliest intact stroke starts.
        let mut end = pd.primitives.len();
        for decoration in [&runtime.ring, &runtime.active, &runtime.hover]
            .into_iter()
            .flatten()
        {
            if decoration.border_owner == Some(id) {
                if let Some(start) = stroke_start(pd, decoration) {
                    end = end.min(start);
                }
            }
        }
        end
    })
}

/// Indices of the hover/press/focus background washes currently inserted in
/// `id`'s paint (`usize::MAX` for none). They are decorations: bounds and
/// anchoring skip them, since a toggle's halo reaches past the control.
pub(crate) fn decoration_washes(runtime: &Runtime, id: WidgetId) -> [usize; 3] {
    runtime.with(|rt| {
        let rt = rt.borrow();
        let mut washes = [usize::MAX; 3];
        for (slot, decoration) in [&rt.ring, &rt.active, &rt.hover].into_iter().enumerate() {
            if let Some((owner, position)) = decoration.as_ref().and_then(|d| d.background) {
                if owner == id {
                    washes[slot] = position;
                }
            }
        }
        washes
    })
}

/// Returns `(ordinary_primitive_end, decoration_washes)` for `id` in a single
/// widget-runtime borrow.
fn paint_decoration_bounds(runtime: &Runtime, id: WidgetId, pd: &PaintData) -> (usize, [usize; 3]) {
    runtime.with(|rt| {
        let rt = rt.borrow();
        let mut washes = [usize::MAX; 3];
        if rt.tooltip_nodes.contains_key(id) {
            return (0, washes);
        }
        for (slot, decoration) in [&rt.ring, &rt.active, &rt.hover].into_iter().enumerate() {
            if let Some((owner, position)) = decoration.as_ref().and_then(|d| d.background) {
                if owner == id {
                    washes[slot] = position;
                }
            }
        }
        if let Some(tooltip) = own_paint_tooltip(&rt, id) {
            return (tooltip.base_primitive_end.min(pd.primitives.len()), washes);
        }
        let mut end = pd.primitives.len();
        for decoration in [&rt.ring, &rt.active, &rt.hover].into_iter().flatten() {
            if decoration.border_owner == Some(id) {
                if let Some(start) = stroke_start(pd, decoration) {
                    end = end.min(start);
                }
            }
        }
        (end, washes)
    })
}

/// The bounding box of a node's current paint primitives — the rect the ring
/// hugs. Primitive bounds (not the layout rect) because a stretched layout box
/// can be wider than the pixels the widget actually painted.
pub fn paint_bounds(runtime: &Runtime, scene: &Scene, id: WidgetId) -> Option<Rect> {
    let pd = scene.paint(id)?;
    let (primitive_end, washes) = paint_decoration_bounds(runtime, id, pd);
    // A text area's ring outlines its frame, the surface painted first. Its
    // lines and carets may reach past the frame (rows above a scrolled
    // viewport, a caret at the edge) and must not stretch the ring.
    let primitive_end = if scene.node(id).map(|node| node.kind) == Some(WidgetKind::TextArea)
        && matches!(pd.primitives.first(), Some(Primitive::SolidRect { .. }))
    {
        1
    } else {
        primitive_end
    };
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (index, prim) in pd.primitives[..primitive_end].iter().enumerate() {
        if washes.contains(&index) {
            continue;
        }
        let (x0, y0, x1, y1) = match *prim {
            Primitive::SolidRect { rect, .. }
            | Primitive::StrokeRect { rect, .. }
            | Primitive::GlyphQuad { rect, .. }
            | Primitive::ImageQuad { rect, .. } => {
                (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
            }
            Primitive::Line {
                from, to, width, ..
            } => (
                from.x.min(to.x) - width * 0.5,
                from.y.min(to.y) - width * 0.5,
                from.x.max(to.x) + width * 0.5,
                from.y.max(to.y) + width * 0.5,
            ),
        };
        min_x = min_x.min(x0);
        min_y = min_y.min(y0);
        max_x = max_x.max(x1);
        max_y = max_y.max(y1);
    }
    if min_x.is_finite() && max_x > min_x && max_y > min_y {
        Some(Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
    } else {
        None
    }
}

/// Bounds all paint in a semantic target's subtree and returns the last painted
/// descendant as the decoration owner. Containers such as clickable table rows
/// paint through children, so attaching their feedback to that final descendant
/// keeps it above every cell in the wgpu painter's tree order.
fn decoration_geometry(runtime: &Runtime, scene: &Scene, id: WidgetId) -> Option<(Rect, WidgetId)> {
    fn visit(
        runtime: &Runtime,
        scene: &Scene,
        id: WidgetId,
        bounds: &mut Option<Rect>,
        owner: &mut Option<WidgetId>,
    ) {
        if let Some(rect) = paint_bounds(runtime, scene, id) {
            *bounds = Some(match *bounds {
                Some(current) => current.union(&rect),
                None => rect,
            });
            *owner = Some(id);
        }
        if let Some(node) = scene.node(id) {
            for child in &node.children {
                visit(runtime, scene, *child, bounds, owner);
            }
        }
    }

    let mut bounds = None;
    let mut owner = None;
    visit(runtime, scene, id, &mut bounds, &mut owner);
    bounds.zip(owner)
}

/// What a decoration on `id` is sized from, to tell when it needs laying
/// again: its subtree's paint bounds, and for a scroll view also its own
/// viewport, which its ring outlines whatever the content paints. The two
/// are kept apart because content taller than the viewport would hide a
/// viewport change inside their union.
fn decoration_extent(runtime: &Runtime, scene: &Scene, id: WidgetId) -> Option<DecorationExtent> {
    let (geometry, _) = decoration_geometry(runtime, scene, id)?;
    Some((
        geometry,
        scroll_viewport(scene, id),
        clip_sides(scene, id),
        fixed_clip_rows(scene, id),
        scene.is_effectively_visible(id),
    ))
}

/// What [`decoration_extent`] compares: paint bounds, a scroll view's
/// viewport, the clip's sides and rows, and whether the target shows. A
/// decoration laid while its target was hidden was sized from a box that
/// paints nothing, so showing it again lays the decoration again.
type DecorationExtent = (Rect, Option<Rect>, (f32, f32), (f32, f32), bool);

/// The left and right edges of the clip `id` paints under, in its layout
/// space. An outset ring steps in to them, so a clip that moves while the
/// control stays put changes the ring.
fn clip_sides(scene: &Scene, id: WidgetId) -> (f32, f32) {
    let (offset, clip) = scene.composite_context(id);
    (clip.x - offset.x, clip.right() - offset.x)
}

fn scroll_viewport(scene: &Scene, id: WidgetId) -> Option<Rect> {
    (scene.node(id).map(|node| node.kind) == Some(WidgetKind::Scroll))
        .then(|| scene.layout(id).map(|layout| layout.rect))
        .flatten()
}

/// Appends one [`Primitive::StrokeRect`] band of `width` just inside `rect`
/// grown by `-inset` (a negative inset puts the ring outside `rect`). `radius`
/// is the corner radius of the shape being outlined; an outset ring adds the
/// outset to it, so the ring stays concentric with the control.
fn push_ring_stroke(
    pd: &mut PaintData,
    rect: Rect,
    inset: f32,
    radius: f32,
    width: f32,
    color: Color,
) {
    let rect = Rect::new(
        rect.x + inset,
        rect.y + inset,
        (rect.width - 2.0 * inset).max(0.0),
        (rect.height - 2.0 * inset).max(0.0),
    );
    pd.primitives.push(Primitive::StrokeRect {
        rect,
        color,
        corner_radius: (radius - inset).max(0.0),
        width,
    });
}

/// Corner radius of the surface a control's ring should follow: the
/// largest solid rect in `owner`'s own paint, skipping hover and press washes
/// (a toggle's halo is bigger than the control). A control with no surface
/// (text, a row of cells) gets `0`.
/// Base corner radius of a focus ring on a square tab or row.
const NAV_RING_RADIUS: f32 = 3.0;

fn surface_radius(runtime: &Runtime, scene: &Scene, owner: WidgetId) -> f32 {
    let Some(paint) = scene.paint(owner) else {
        return 0.0;
    };
    // A text area's frame is its first primitive. A frame pinned to a scrolled
    // viewport can be smaller than a wash or caret drawn inside it.
    if scene.node(owner).map(|node| node.kind) == Some(WidgetKind::TextArea) {
        if let Some(Primitive::SolidRect { corner_radius, .. }) = paint.primitives.first() {
            return *corner_radius;
        }
    }
    let end = ordinary_primitive_end(runtime, owner, paint);
    let washes = decoration_washes(runtime, owner);
    let mut best = (0.0_f32, 0.0_f32);
    for (index, primitive) in paint.primitives[..end].iter().enumerate() {
        if washes.contains(&index) {
            continue;
        }
        if let Primitive::SolidRect {
            rect,
            corner_radius,
            ..
        } = *primitive
        {
            let area = rect.width * rect.height;
            if area > best.0 {
                best = (area, corner_radius);
            }
        }
    }
    best.1
}

/// The ring `rect` grown by `-inset` (outset), with its left and right edges
/// held inside the clip that `id` paints under. Above and below, a viewport
/// scrolls, so the reveal makes the room there; outside any viewport nothing
/// can, and the top and bottom are held inside the clip and the window too,
/// so a control flush with the window's edge (a status bar) keeps its whole
/// ring. Returns the rect, radius and inset for [`push_ring_stroke`];
/// unchanged when the ring fits.
fn clamp_ring_to_clip_sides(
    scene: &Scene,
    id: WidgetId,
    rect: Rect,
    radius: f32,
    inset: f32,
) -> (Rect, f32, f32) {
    let (min_x, max_x) = clip_sides(scene, id);
    let (min_y, max_y) = fixed_clip_rows(scene, id);
    let (left, right) = (rect.x + inset, rect.right() - inset);
    let (top, bottom) = (rect.y + inset, rect.bottom() - inset);
    if left >= min_x && right <= max_x && top >= min_y && bottom <= max_y {
        return (rect, radius, inset);
    }
    let (left, right) = (left.max(min_x), right.min(max_x));
    let (top, bottom) = (top.max(min_y), bottom.min(max_y));
    let grown = Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0));
    (grown, radius - inset, 0.0)
}

/// The top and bottom a ring of `id` may reach, in its layout space: the
/// clip's and the window's when no scroll viewport holds `id`, unbounded
/// inside one.
fn fixed_clip_rows(scene: &Scene, id: WidgetId) -> (f32, f32) {
    let mut node = scene.node(id).and_then(|node| node.parent);
    while let Some(parent) = node {
        if scene.node(parent).map(|node| node.kind) == Some(WidgetKind::Scroll) {
            return (f32::NEG_INFINITY, f32::INFINITY);
        }
        node = scene.node(parent).and_then(|node| node.parent);
    }
    let (offset, clip) = scene.composite_context(id);
    let (mut top, mut bottom) = (clip.y, clip.bottom());
    if let Some(window) = scene
        .root()
        .and_then(|root| scene.layout(root))
        .map(|layout| layout.rect)
    {
        top = top.max(window.y);
        bottom = bottom.min(window.bottom());
    }
    (top - offset.y, bottom - offset.y)
}

/// Strips a previously-appended focus ring — the trailing [`FOCUS_RING_PRIMS`]
/// primitives, verified against the exact outer/inner pattern so nothing else
/// (a link's underline, a caret) is ever eaten. Returns `true` if a ring was
/// removed; `false` when none was present (e.g. a state re-emit already cleared
/// the whole primitive set).
pub fn strip_focus_decoration(runtime: &Runtime, scene: &mut Scene, id: WidgetId) -> bool {
    let decoration = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        if rt.ring.as_ref().is_some_and(|ring| ring.target == id) {
            rt.ring.take()
        } else {
            None
        }
    });
    decoration.is_some_and(|decoration| {
        // The tooltip the ring brought up goes with it; a pointer resting on
        // the control brings it back when it moves.
        runtime.with(|rt| {
            if let Some(tooltip) = rt.borrow_mut().hover_tooltips.get_mut(id) {
                if tooltip.on_focus {
                    show_tooltip(scene, id, tooltip, false);
                }
            }
        });
        strip_applied_interaction(runtime, scene, decoration, Layer::Ring)
    })
}

/// Draws the keyboard **focus outline** on `id` (SOUL §6.3): the same custom
/// 3px inset box used by the native HTML renderer. Its color is derived by
/// [`Theme::focus_color`] to retain at least 3:1 contrast against the theme's
/// common adjacent surfaces. Idempotent: an existing outline is stripped before
/// the new one is appended.
pub(crate) fn apply_focus_ring(runtime: &Runtime, scene: &mut Scene, id: WidgetId) {
    if scene.node(id).is_none() {
        return;
    }
    // One ring at a time: the ring another control still wears goes first,
    // or it would stay painted after its record is overwritten below.
    let worn = runtime.with(|rt| rt.borrow().ring.as_ref().map(|ring| ring.target));
    if let Some(other) = worn.filter(|&other| other != id) {
        remove_focus_ring(runtime, scene, other);
    }
    strip_focus_decoration(runtime, scene, id);
    let Some(component) = interaction_component(scene, id) else {
        return;
    };
    let theme = theme_for(runtime, id);
    let mut style = theme.interaction_style(component, InteractionState::Focus);
    if style == InteractionStyle::NONE {
        style.border = Some(theme.focus_color());
    }
    // The keyboard cursor in an open option list is the row hover wash, so
    // keys and pointer mark the row Enter picks the same way; the chosen
    // row keeps its tint and check mark.
    // It wears the ring too, as a menu row does, so the keyboard's row
    // reads apart from the chosen one, whose tint is close to the wash.
    if scene.node(id).map(|node| node.kind) == Some(WidgetKind::DropdownOption) {
        let ring = style.border;
        style = theme.interaction_style(component, InteractionState::Hover);
        style.border = ring;
    }
    // A menu row under the keyboard gets the pointer's wash under its ring,
    // so the row Enter runs reads as plainly as a hovered one.
    if scene
        .a11y(id)
        .is_some_and(|a| Role::from_u16(a.role) == Role::MenuItem)
    {
        // The pointer's wash on this row comes off: the ring's own wash
        // takes its place, and the two stacked would sink the text.
        let hovered =
            runtime.with(|rt| rt.borrow().hover.as_ref().map(|hover| hover.target)) == Some(id);
        if hovered {
            strip_hover_decoration(runtime, scene);
        }
        let hover = theme.interaction_style(component, InteractionState::Hover);
        // As strong as a hovered menu row's wash.
        let wash = hover.background.map(|mut wash| {
            wash.a = wash.a.saturating_add(wash.a / 2);
            wash
        });
        style.background = style.background.or(wash);
    }
    // A field that failed validation keeps saying so while it has focus: the
    // ring would otherwise cover its error outline.
    if scene
        .a11y(id)
        .is_some_and(|a| StateFlags(a.state).contains(StateFlags::INVALID))
    {
        style.border = Some(theme.invalid_color());
    }
    if let Some(decoration) = apply_interaction_style(runtime, scene, id, style, FOCUS_RING_W) {
        runtime.with(|rt| rt.borrow_mut().ring = Some(decoration));
        show_ring_tooltip(runtime, scene, id);
    }
}

/// Shows the whole of a label cut short while `id` wears the focus ring, for the
/// keys as for the pointer. Not over the control's own open menu, which calls
/// this again when it closes.
pub(crate) fn show_ring_tooltip(runtime: &Runtime, scene: &mut Scene, id: WidgetId) {
    if crate::widgets::context_menu::context_menu_open_for(runtime, id) {
        return;
    }
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        if rt.ring.as_ref().map(|ring| ring.target) != Some(id) {
            return;
        }
        if let Some(tooltip) = rt.hover_tooltips.get_mut(id) {
            if tooltip.on_focus {
                show_tooltip(scene, id, tooltip, true);
            }
        }
    });
}

/// Removes the focus ring from `id` on blur (SOUL §6.3). Safe when no ring is
/// present (for example, an intervening re-emit cleared the primitives).
pub(crate) fn remove_focus_ring(runtime: &Runtime, scene: &mut Scene, id: WidgetId) -> bool {
    let removed = strip_focus_decoration(runtime, scene, id);
    if removed {
        scene.mark_dirty(id, DirtyFlags::PAINT);
    }
    removed
}

/// Makes the generic focus indicator match the current input modality. Returns
/// whether paint changed. Editables are intentionally unaffected: their focused
/// border and caret are part of their own paint rather than the generic ring.
pub fn set_focus_ring_visible(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    visible: bool,
) -> bool {
    let Some(kind) = scene.node(id).map(|node| node.kind) else {
        return false;
    };
    // A field shows its ring however it got focus, as CSS :focus-visible
    // does for text inputs: typing goes there next, whatever moved focus.
    let visible = visible || matches!(kind, WidgetKind::TextInput | WidgetKind::TextArea);
    // Only a control that can hold focus wears the ring. One that is, or has
    // just become, disabled never does, whatever asked for it.
    let visible = visible
        && !scene
            .a11y(id)
            .is_some_and(|a| StateFlags(a.state).contains(StateFlags::DISABLED));
    let wearing = runtime.with(|rt| {
        rt.borrow()
            .ring
            .as_ref()
            .is_some_and(|decoration| decoration.target == id)
    });
    if visible {
        if wearing {
            false
        } else {
            apply_focus_ring(runtime, scene, id);
            runtime.with(|rt| {
                rt.borrow()
                    .ring
                    .as_ref()
                    .is_some_and(|decoration| decoration.target == id)
            })
        }
    } else {
        // The ring marks focus, which `id` now holds: one left on another
        // control is stale.
        let worn = runtime.with(|rt| rt.borrow().ring.as_ref().map(|ring| ring.target));
        let stale = worn
            .filter(|&other| other != id)
            .is_some_and(|other| remove_focus_ring(runtime, scene, other));
        remove_focus_ring(runtime, scene, id) | stale
    }
}

/// Re-applies the ring after a state dispatch **cleared-and-refilled** a focused
/// widget's paint (checkbox / switch / radio toggle, slider adjust) — otherwise
/// activating a focused control would silently drop its ring (SOUL §6.3). A no-op
/// unless `id` is the current ring wearer.
pub(crate) fn reapply_focus_ring(runtime: &Runtime, scene: &mut Scene, id: WidgetId) {
    let (ring, hover, active) = runtime.with(|rt| {
        let rt = rt.borrow();
        (
            rt.ring.as_ref().map(|decoration| decoration.target),
            rt.hover.as_ref().map(|decoration| decoration.target),
            rt.active.as_ref().map(|decoration| decoration.target),
        )
    });
    let hovered = hover == Some(id);
    let pressed = active == Some(id);
    // Hover sits under press, and press under the ring. Laying a layer again
    // first lifts the ones above it, also when they sit on another target whose
    // paint overlaps `id`'s (a pressed scroll view under a hovered row of it):
    // laid on top of them, it would take their colours for the ones to put back.
    let active = active.filter(|&target| pressed || (hovered && shares_nodes(scene, target, id)));
    let ring = ring.filter(|&target| {
        target == id || ((hovered || pressed) && shares_nodes(scene, target, id))
    });
    if let Some(target) = ring {
        remove_focus_ring(runtime, scene, target);
    }
    if active.is_some() {
        strip_active_decoration(runtime, scene);
    }
    if hovered {
        apply_hover_decoration(runtime, scene, id);
    }
    if let Some(target) = active {
        apply_active_decoration(runtime, scene, target);
    }
    if let Some(target) = ring {
        apply_focus_ring(runtime, scene, target);
    }
}

/// Lays hover, press and focus again on any target whose subtree's paint
/// bounds moved or resized since the decoration was sized. Layout only slides
/// a node's primitives to its new origin, so a ring or wash sized for a row
/// that has since stretched or shrunk (a window resize, a remount restoring
/// focus before its first layout) would keep the old size. The settle pass
/// calls this after a layout pass.
pub(crate) fn relay_moved_decorations(runtime: &Runtime, scene: &mut Scene) {
    let targets = runtime.with(|rt| {
        let rt = rt.borrow();
        [&rt.hover, &rt.active, &rt.ring].map(|d| {
            d.as_ref().map(|d| {
                (
                    d.target,
                    (d.bounds, d.viewport, d.clip_sides, d.clip_rows, d.visible),
                )
            })
        })
    });
    let mut relaid: [Option<WidgetId>; 3] = [None; 3];
    for (slot, (target, extent)) in targets.into_iter().flatten().enumerate() {
        // A hidden control (a breakpoint took it out) paints nothing, and its
        // box says nothing about where it shows again: its decoration keeps
        // the extent it was sized from until it shows.
        if relaid.contains(&Some(target)) || !scene.is_effectively_visible(target) {
            continue;
        }
        let moved = decoration_extent(runtime, scene, target).is_some_and(|now| now != extent);
        if moved {
            reapply_focus_ring(runtime, scene, target);
            relaid[slot] = Some(target);
        }
    }
}

/// Re-applies hover, press and focus after `id`'s paint was **cleared and
/// refilled** from scratch (checkbox / switch / radio toggle, slider adjust).
///
/// The refill already dropped every primitive the decorations had added to
/// `id`, so their records for `id` point at the new paint. Stripping them the
/// usual way would delete whatever now sits at those indices: a hovered,
/// pressed slider lost its rail and fill on the first scrub step. This forgets
/// those records without touching the paint, then lays the decorations again.
pub(crate) fn redecorate_after_refill(runtime: &Runtime, scene: &mut Scene, id: WidgetId) {
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let rt = &mut *rt;
        for decoration in [&mut rt.ring, &mut rt.active, &mut rt.hover]
            .into_iter()
            .flatten()
        {
            decoration.foreground.retain(|restore| restore.owner != id);
            if decoration.border_owner == Some(id) {
                decoration.border_owner = None;
                decoration.border_tail = 0;
            }
            if decoration.background.is_some_and(|(owner, _)| owner == id) {
                decoration.background = None;
            }
        }
    });
    reapply_focus_ring(runtime, scene, id);
}

/// The decorations taken off by [`lift_decorations`], to be laid again by
/// [`restore_decorations`].
#[derive(Default)]
pub(crate) struct LiftedDecorations {
    ring: Option<WidgetId>,
    active: Option<WidgetId>,
    hover: Option<WidgetId>,
}

impl LiftedDecorations {
    /// Forgets the lifted focus ring unless `keep` says its target still
    /// holds focus: the repaint took focus from it.
    pub(crate) fn drop_ring_unless(&mut self, keep: impl FnOnce(WidgetId) -> bool) {
        self.ring = self.ring.filter(|&id| keep(id));
    }
}

/// Takes hover, press and focus decoration off, for a repaint of `id` and the
/// nodes under it that would otherwise leave them pointing at primitives that
/// no longer exist. A decoration on `id`, a node below it or an ancestor
/// (a scroll view recolours everything it holds) reaches that paint. When none
/// does, nothing is lifted and the others are left alone; when one does, all
/// three come off together so that [`restore_decorations`] can stack them in
/// their order again. Pairs with [`restore_decorations`] around the repaint.
pub(crate) fn lift_decorations(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
) -> LiftedDecorations {
    let (ring, active, hover) = runtime.with(|rt| {
        let rt = rt.borrow();
        (
            rt.ring.as_ref().map(|d| d.target),
            rt.active.as_ref().map(|d| d.target),
            rt.hover.as_ref().map(|d| d.target),
        )
    });
    let touched = [ring, active, hover]
        .into_iter()
        .flatten()
        .any(|target| shares_nodes(scene, target, id));
    if !touched {
        return LiftedDecorations::default();
    }
    if let Some(target) = ring {
        remove_focus_ring(runtime, scene, target);
    }
    if active.is_some() {
        strip_active_decoration(runtime, scene);
    }
    if hover.is_some() {
        strip_hover_decoration(runtime, scene);
    }
    LiftedDecorations {
        ring,
        active,
        hover,
    }
}

/// Lays again what [`lift_decorations`] took off, on the repainted nodes. A
/// target that has left the scene meanwhile is dropped.
pub(crate) fn restore_decorations(runtime: &Runtime, scene: &mut Scene, lifted: LiftedDecorations) {
    let live = |scene: &Scene, id: WidgetId| scene.node(id).is_some();
    if let Some(target) = lifted.hover.filter(|&t| live(scene, t)) {
        apply_hover_decoration(runtime, scene, target);
    }
    if let Some(target) = lifted.active.filter(|&t| live(scene, t)) {
        apply_active_decoration(runtime, scene, target);
    }
    if let Some(target) = lifted.ring.filter(|&t| live(scene, t)) {
        apply_focus_ring(runtime, scene, target);
    }
}

/// The right edge of the label a radio row (`Radio::row`) lies over: the paint
/// of the stack the row shares with its labels, on the row's line. `None` when
/// nothing but the dot is painted there.
fn radio_row_label_end(runtime: &Runtime, scene: &Scene, id: WidgetId, row: Rect) -> Option<f32> {
    // The marks and the labels are two layers of one stack, a level or two up.
    let mut stack = scene.node(id).and_then(|node| node.parent);
    for _ in 0..3 {
        let node = scene.node(stack?)?;
        if node.kind == WidgetKind::Stack {
            break;
        }
        stack = node.parent;
    }
    let stack = stack.filter(|&s| scene.node(s).is_some_and(|n| n.kind == WidgetKind::Stack))?;
    let (top, bottom) = (row.y, row.y + row.height);
    let mut end: Option<f32> = None;
    let mut pending = vec![stack];
    while let Some(node) = pending.pop() {
        let Some(n) = scene.node(node) else {
            continue;
        };
        if n.kind == WidgetKind::Radio {
            continue;
        }
        if let Some(bounds) = paint_bounds(runtime, scene, node) {
            let middle = bounds.y + bounds.height * 0.5;
            if bounds.height <= row.height
                && (top..=bottom).contains(&middle)
                && bounds.x >= row.x
                && bounds.right() <= row.right() + 0.5
            {
                end = Some(end.map_or(bounds.right(), |e| e.max(bounds.right())));
            }
        }
        pending.extend(n.children.iter().copied());
    }
    end
}

/// Whether the focus ring of a control of this kind stands outside its box.
fn ring_outsets(component: Option<InteractionComponent>, kind: Option<WidgetKind>) -> bool {
    matches!(
        component,
        Some(
            InteractionComponent::Button
                | InteractionComponent::FilledButton
                | InteractionComponent::Toggle
        )
    ) || kind == Some(WidgetKind::Link)
}

/// How far the keyboard focus ring of `id` reaches past the control's box:
/// the gap plus the stroke for a free-standing control, `0` for one whose ring
/// sits on or inside its edge. A reveal adds this, so the ring is not cut off
/// at the edge of the viewport it scrolled into.
pub fn focus_ring_reach(scene: &Scene, id: WidgetId) -> f32 {
    let kind = scene.node(id).map(|node| node.kind);
    if ring_outsets(interaction_component(scene, id), kind) {
        FOCUS_RING_W + FOCUS_RING_GAP
    } else {
        0.0
    }
}

fn interaction_component(scene: &Scene, id: WidgetId) -> Option<InteractionComponent> {
    match scene.node(id)?.kind {
        WidgetKind::Button => Some(InteractionComponent::Button),
        WidgetKind::Tab
        | WidgetKind::ListItem
        | WidgetKind::TableRow
        | WidgetKind::Link
        | WidgetKind::DropdownOption => Some(InteractionComponent::Navigation),
        WidgetKind::Checkbox | WidgetKind::Slider | WidgetKind::Switch | WidgetKind::Radio => {
            Some(InteractionComponent::Toggle)
        }
        WidgetKind::TextInput | WidgetKind::TextArea | WidgetKind::Dropdown => {
            Some(InteractionComponent::Editable)
        }
        WidgetKind::Scroll
        | WidgetKind::TerminalGrid
        | WidgetKind::Image
        | WidgetKind::RichText => Some(InteractionComponent::RawSurface),
        _ => None,
    }
}

/// The component whose hover and pressed states `id` wears. A button with the solid fill is
/// its own component, so a theme can darken the fill and tint the other kinds.
fn styled_component(
    runtime: &Runtime,
    scene: &Scene,
    id: WidgetId,
) -> Option<InteractionComponent> {
    let component = interaction_component(scene, id)?;
    if component == InteractionComponent::Button
        && runtime.with(|rt| rt.borrow().button_appearances.get(id).copied())
            == Some(crate::widgets::ButtonAppearance::Solid)
    {
        return Some(InteractionComponent::FilledButton);
    }
    Some(component)
}

/// Adjusts the stroke tails of the decorations still applied to `owner` when a
/// stroke of `prims` primitives is stacked on the end of it (`removed_tail` is
/// `None`: every existing stroke gains them after it) or taken out of the middle
/// (strokes that were below it, with a longer tail, lose them).
fn retail_strokes(runtime: &Runtime, owner: WidgetId, removed_tail: Option<usize>, prims: usize) {
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let rt = &mut *rt;
        for decoration in [&mut rt.ring, &mut rt.active, &mut rt.hover]
            .into_iter()
            .flatten()
        {
            if decoration.border_owner != Some(owner) {
                continue;
            }
            match removed_tail {
                None => decoration.border_tail += prims,
                Some(tail) if decoration.border_tail > tail => {
                    decoration.border_tail -= prims;
                }
                Some(_) => {}
            }
        }
    });
}

/// Where a decoration sits in the stack its colours compose in: hover at the
/// bottom, press above it, the focus ring on top. Every path that lays a
/// decoration first lifts the ones above it, so this order always holds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Layer {
    Hover,
    Press,
    Ring,
}

/// Hands `restore`'s colour to the lowest decoration above `layer` that
/// recoloured the same primitive. That decoration recorded `layer`'s colour as
/// the one to put back, which is wrong once `layer` is gone. Returns whether a
/// decoration above took it, in which case the paint keeps the colour shown.
fn pass_restore_up(runtime: &Runtime, layer: Layer, restore: &PrimitiveColorRestore) -> bool {
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let rt = &mut *rt;
        for (above, decoration) in [(Layer::Press, &mut rt.active), (Layer::Ring, &mut rt.ring)] {
            if above <= layer {
                continue;
            }
            let Some(decoration) = decoration else {
                continue;
            };
            if let Some(upper) = decoration
                .foreground
                .iter_mut()
                .find(|upper| upper.owner == restore.owner && upper.index == restore.index)
            {
                upper.color = restore.color;
                return true;
            }
        }
        false
    })
}

fn strip_applied_interaction(
    runtime: &Runtime,
    scene: &mut Scene,
    mut decoration: AppliedInteraction,
    layer: Layer,
) -> bool {
    if !decoration.foreground.is_empty() {
        let has_upper_fg = runtime.with(|rt| {
            let rt = rt.borrow();
            let active_has = layer < Layer::Press
                && rt.active.as_ref().is_some_and(|d| !d.foreground.is_empty());
            let ring_has =
                layer < Layer::Ring && rt.ring.as_ref().is_some_and(|d| !d.foreground.is_empty());
            active_has || ring_has
        });
        let mut i = 0;
        while i < decoration.foreground.len() {
            let owner = decoration.foreground[i].owner;
            if has_upper_fg {
                let restore = &decoration.foreground[i];
                i += 1;
                if pass_restore_up(runtime, layer, restore) {
                    continue;
                }
                if let Some(primitive) = scene
                    .paint_mut(restore.owner)
                    .primitives
                    .get_mut(restore.index)
                {
                    match primitive {
                        Primitive::GlyphQuad { color, .. }
                        | Primitive::Line { color, .. }
                        | Primitive::StrokeRect { color, .. } => {
                            *color = restore.color;
                        }
                        Primitive::ImageQuad { tint, .. } => *tint = restore.color,
                        Primitive::SolidRect { color, .. } => *color = restore.color,
                    }
                }
            } else {
                // Fast path: no upper layer has foreground restores, so batch
                // all contiguous restores belonging to `owner` under one `paint_mut`.
                let primitives = &mut scene.paint_mut(owner).primitives;
                while i < decoration.foreground.len() && decoration.foreground[i].owner == owner {
                    let restore = &decoration.foreground[i];
                    i += 1;
                    if let Some(primitive) = primitives.get_mut(restore.index) {
                        match primitive {
                            Primitive::GlyphQuad { color, .. }
                            | Primitive::Line { color, .. }
                            | Primitive::StrokeRect { color, .. } => {
                                *color = restore.color;
                            }
                            Primitive::ImageQuad { tint, .. } => *tint = restore.color,
                            Primitive::SolidRect { color, .. } => *color = restore.color,
                        }
                    }
                }
            }
        }
    }
    if decoration.foreground.capacity() > 0 {
        decoration.foreground.clear();
        let buffer = std::mem::take(&mut decoration.foreground);
        runtime.with(|rt| rt.borrow_mut().restore_pool.push(buffer));
    }
    if let Some(owner) = decoration.border_owner {
        if let Some(start) = scene
            .paint(owner)
            .and_then(|pd| stroke_start(pd, &decoration))
        {
            let prims = stroke_prims(&decoration);
            scene
                .paint_mut(owner)
                .primitives
                .drain(start..start + prims);
            retail_strokes(runtime, owner, Some(decoration.border_tail), prims);
        }
    }
    if let Some((owner, position)) = decoration.background {
        if scene.paint(owner).is_some_and(|paint| {
            matches!(
                paint.primitives.get(position),
                Some(Primitive::SolidRect { .. })
            )
        }) {
            scene.paint_mut(owner).primitives.remove(position);
            runtime.with(|rt| {
                let mut rt = rt.borrow_mut();
                let rt = &mut *rt;
                for decoration in [&mut rt.ring, &mut rt.active, &mut rt.hover]
                    .into_iter()
                    .flatten()
                {
                    for restore in &mut decoration.foreground {
                        if restore.owner == owner && restore.index >= position {
                            restore.index = restore.index.saturating_sub(1);
                        }
                    }
                    if let Some((wash_owner, pos)) = &mut decoration.background {
                        if *wash_owner == owner && *pos >= position {
                            *pos = pos.saturating_sub(1);
                        }
                    }
                }
                if let Some(tooltip) = rt
                    .hover_tooltips
                    .get_mut(owner)
                    .filter(|tooltip| tooltip.node.is_none())
                {
                    if position < tooltip.background {
                        tooltip.background = tooltip.background.saturating_sub(1);
                        tooltip.glyph_start = tooltip.glyph_start.saturating_sub(1);
                        tooltip.glyph_end = tooltip.glyph_end.saturating_sub(1);
                    }
                    tooltip.base_primitive_end = tooltip.base_primitive_end.saturating_sub(1);
                }
            });
        }
    }
    true
}

/// Recolours the foreground primitives of `id` and its descendants to `next`,
/// recording each original colour so the decoration can be undone. `wash` is
/// the background wash the same decoration just inserted, which is not
/// foreground: a link's own rect would otherwise be taken for its underline.
fn recolor_foreground(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    next: Color,
    wash: Option<(WidgetId, usize)>,
    restores: &mut Vec<PrimitiveColorRestore>,
) {
    let end = scene
        .paint(id)
        .map_or(0, |paint| ordinary_primitive_end(runtime, id, paint));
    let before = restores.len();
    // A link's underline is a rect drawn in its ink, so it follows the text.
    let link = scene
        .node(id)
        .is_some_and(|node| node.kind == WidgetKind::Link);
    // A decoration of an ancestor lays its wash on the last painted descendant,
    // which can be a link: those washes are rects too, but not underlines.
    let washes = decoration_washes(runtime, id);
    for (index, primitive) in scene.paint_mut(id).primitives[..end].iter_mut().enumerate() {
        if washes.contains(&index) || wash == Some((id, index)) {
            continue;
        }
        let color = match primitive {
            Primitive::GlyphQuad { color, .. } | Primitive::Line { color, .. } => color,
            Primitive::ImageQuad { tint, .. } => tint,
            Primitive::SolidRect { color, .. } if link => color,
            Primitive::SolidRect { .. } | Primitive::StrokeRect { .. } => continue,
        };
        restores.push(PrimitiveColorRestore {
            owner: id,
            index,
            color: *color,
        });
        *color = next;
    }
    if restores.len() > before {
        scene.mark_dirty(id, DirtyFlags::PAINT);
    }
    // Children are copied out one at a time by index: the borrow of the scene
    // ends before each recursive call, and no list of the subtree is built.
    let mut child = 0;
    while let Some(next_child) = scene
        .node(id)
        .and_then(|node| node.children.get(child).copied())
    {
        recolor_foreground(runtime, scene, next_child, next, wash, restores);
        child += 1;
    }
}

/// The least contrast a state's label colour needs against a button's fill
/// before the state may recolour the label.
const MIN_STATE_LABEL_CONTRAST: f32 = 4.5;

/// The opaque fill a button's label sits on: the last opaque rectangle
/// painted before its first glyph.
fn button_fill(scene: &Scene, id: WidgetId) -> Option<Color> {
    let paint = scene.paint(id)?;
    paint
        .primitives
        .iter()
        .take_while(|p| !matches!(p, Primitive::GlyphQuad { .. }))
        .filter_map(|p| match *p {
            Primitive::SolidRect { color, .. } if color.a == 255 => Some(color),
            _ => None,
        })
        .last()
}

/// The body of a solid button that paints a block shadow: the layout box
/// without the shadow's offset strip. `None` for anything else.
fn shadowed_button_body(scene: &Scene, id: WidgetId) -> Option<Rect> {
    let node = scene.node(id)?;
    if node.kind != WidgetKind::Button {
        return None;
    }
    let layout = scene.layout(id)?.rect;
    let paint = scene.paint(id)?;
    // The shadow is the first primitive, the body's size, pushed down and
    // right of the layout origin by the shadow depth.
    let Some(Primitive::SolidRect { rect: shadow, .. }) = paint.primitives.first() else {
        return None;
    };
    let dx = shadow.x - layout.x;
    let dy = shadow.y - layout.y;
    let is_shadow = dx > 0.5
        && (dx - dy).abs() < 0.01
        && (shadow.width + dx - layout.width).abs() < 0.5
        && (shadow.height + dy - layout.height).abs() < 0.5;
    is_shadow.then(|| Rect::new(layout.x, layout.y, shadow.width, shadow.height))
}

/// Room a link's hover wash and focus ring leave around its glyphs.
const LINK_DECORATION_PAD_X: f32 = 4.0;
const LINK_DECORATION_PAD_Y: f32 = 2.0;

/// Thickness of the rule under a link button under the pointer.
const LINK_RULE_W: f32 = 1.0;
/// Gap between the baseline of a link button's label and its rule.
const LINK_RULE_GAP: f32 = 2.0;

/// The rule under the label of a button with the link appearance, and the
/// label's colour: from the first glyph to the last, a little under the
/// baseline. `None` for any other widget and for a button without glyphs.
fn link_rule(runtime: &Runtime, scene: &Scene, id: WidgetId) -> Option<(Rect, Color)> {
    if scene.node(id)?.kind != WidgetKind::Button
        || runtime.with(|rt| rt.borrow().button_appearances.get(id).copied())
            != Some(crate::widgets::ButtonAppearance::Link)
    {
        return None;
    }
    let paint = scene.paint(id)?;
    let end = ordinary_primitive_end(runtime, id, paint);
    let glyphs: Vec<(Rect, Color)> = paint.primitives[..end]
        .iter()
        .filter_map(|primitive| match *primitive {
            Primitive::GlyphQuad { rect, color, .. } => Some((rect, color)),
            _ => None,
        })
        .collect();
    let (first, ink) = *glyphs.first()?;
    let left = glyphs.iter().map(|(r, _)| r.x).fold(first.x, f32::min);
    let right = glyphs
        .iter()
        .map(|(r, _)| r.x + r.width)
        .fold(first.x + first.width, f32::max);
    // Most glyphs stand on the baseline, so the bottom edge that most of them
    // share is the baseline. A descender or a hyphen ends somewhere else.
    let bottoms: Vec<i32> = glyphs
        .iter()
        .map(|(r, _)| (r.y + r.height).round() as i32)
        .collect();
    let baseline = bottoms
        .iter()
        .copied()
        .max_by_key(|bottom| (bottoms.iter().filter(|b| *b == bottom).count(), *bottom))?;
    Some((
        Rect::new(
            left,
            baseline as f32 + LINK_RULE_GAP,
            right - left,
            LINK_RULE_W,
        ),
        ink,
    ))
}

/// Whether `id` is a list row whose first primitive is its own ground, the
/// rectangle that carries the selection colour.
fn list_row_ground(runtime: &Runtime, scene: &Scene, id: WidgetId) -> bool {
    let flush = runtime.with(|rt| rt.borrow().handlers.get(id).is_some_and(|h| h.flush_row));
    let Some(rect) = scene.layout(id).map(|layout| layout.rect) else {
        return false;
    };
    flush
        && scene.paint(id).is_some_and(|paint| {
            matches!(
                paint.primitives.first(),
                Some(Primitive::SolidRect { rect: ground, .. })
                    if (ground.width - rect.width).abs() < 0.5
                        && (ground.height - rect.height).abs() < 0.5
            )
        })
}

fn apply_interaction_style(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    style: InteractionStyle,
    border_width: f32,
) -> Option<AppliedInteraction> {
    if style == InteractionStyle::NONE {
        return None;
    }
    let (geometry, owner) = decoration_geometry(runtime, scene, id)?;
    let component = interaction_component(scene, id);
    let kind = scene.node(id).map(|node| node.kind);
    let theme = theme_for(runtime, id);
    // A viewport's decoration belongs to the viewport. Its own paint is
    // composited after its content and does not scroll, where paint put on
    // the last thing the content draws would scroll away with it, or sit
    // clipped under the viewport's edge. The geometry stays the content's:
    // that is what tells a decoration it needs laying again.
    let owner = if kind == Some(WidgetKind::Scroll) {
        id
    } else {
        owner
    };
    // A button with a block shadow is washed and ringed around its body. The
    // shadow is the ground it stands on, not part of the face.
    let shadowed_body = shadowed_button_body(scene, id);
    let mut rect = shadowed_body.unwrap_or(geometry);
    // A link's box is its glyphs; its wash and ring get room around them.
    if kind == Some(WidgetKind::Link) {
        rect = Rect::new(
            rect.x - LINK_DECORATION_PAD_X,
            rect.y - LINK_DECORATION_PAD_Y,
            rect.width + 2.0 * LINK_DECORATION_PAD_X,
            rect.height + 2.0 * LINK_DECORATION_PAD_Y,
        );
    }

    // A radio that fills its row (`Radio::row`) lies over its label. The whole
    // row is the target, so the whole row takes the wash and the focus ring, dot
    // and label alike, with a little room before the dot.
    let radio_row = (kind == Some(WidgetKind::Radio)
        && runtime.with(|rt| {
            rt.borrow()
                .handlers
                .get(id)
                .is_some_and(|h| h.radio_row.is_some())
        }))
    .then(|| scene.layout(id).map(|layout| layout.rect))
    .flatten()
    .map(|rect| {
        // The row ends where its label does, not at the far side of the card
        // it spans: a ring across the whole card read as a box around the
        // card's content rather than around one choice.
        let width = radio_row_label_end(runtime, scene, id, rect)
            .map_or(rect.width, |end| (end - rect.x).clamp(0.0, rect.width));
        let row = Rect::new(
            rect.x - RADIO_ROW_PAD,
            rect.y,
            width + 2.0 * RADIO_ROW_PAD,
            rect.height,
        );
        (row, theme.shape.radius(3.0, row.height))
    });
    let background = style.background.map(|color| {
        let shape = theme.shape;
        // A toggle is too small to tint in place: its wash is a soft halo
        // behind the control, round for the round ones.
        // A radio row is washed like any row, not haloed.
        let halo = component == Some(InteractionComponent::Toggle) && radio_row.is_none();
        let (wash, corner_radius) = if let Some(row) = radio_row {
            row
        } else if halo {
            // A radio's box may be as tall as its row. Its halo is a circle
            // around the dot in the middle, not a pill as tall as the row.
            let rect = if kind == Some(WidgetKind::Radio) {
                let side = rect.width.min(rect.height);
                Rect::new(
                    rect.x + (rect.width - side) * 0.5,
                    rect.y + (rect.height - side) * 0.5,
                    side,
                    side,
                )
            } else {
                rect
            };
            let wash = Rect::new(
                rect.x - TOGGLE_HALO,
                rect.y - TOGGLE_HALO,
                rect.width + 2.0 * TOGGLE_HALO,
                rect.height + 2.0 * TOGGLE_HALO,
            );
            let radius = match kind {
                Some(WidgetKind::Checkbox) => shape.radius(6.0, wash.height),
                _ => shape.pill(wash.height),
            };
            (wash, radius)
        } else {
            let radius = shadowed_body
                .and_then(|_| scene.paint(id))
                .and_then(|paint| match paint.primitives.first() {
                    Some(Primitive::SolidRect { corner_radius, .. }) => Some(*corner_radius),
                    _ => None,
                })
                .unwrap_or_else(|| shape.radius(3.0, rect.height));
            (rect, radius)
        };
        // A row that paints nothing itself (a table row: its cells paint) is
        // washed on top of its last painted cell, since a wash under the
        // cells' opaque fills would not show.
        let own_end = scene
            .paint(id)
            .map_or(0, |paint| ordinary_primitive_end(runtime, id, paint));
        let on_top = !halo && own_end == 0;
        let id = if on_top { owner } else { id };
        let end = if on_top {
            scene
                .paint(id)
                .map_or(0, |paint| ordinary_primitive_end(runtime, id, paint))
        } else {
            own_end
        };
        let position = if halo {
            0
        } else if on_top {
            end
        } else if list_row_ground(runtime, scene, id) {
            // A list row draws its ground first and then its bar, dot and avatar
            // disc. The wash goes right over the ground, under those: a disc keeps
            // its own colour whatever state the row is in.
            1.min(end)
        } else {
            scene.paint(id).map_or(0, |paint| {
                paint.primitives[..end]
                    .iter()
                    .position(|primitive| {
                        matches!(
                            primitive,
                            Primitive::GlyphQuad { .. } | Primitive::ImageQuad { .. }
                        )
                    })
                    .unwrap_or(end)
            })
        };
        // Weigh the wash against what it covers: the widget's own opaque
        // fill under it, else the page.
        let backdrop = scene
            .paint(id)
            .and_then(|paint| {
                let (cx, cy) = (wash.x + wash.width * 0.5, wash.y + wash.height * 0.5);
                paint.primitives[..position]
                    .iter()
                    .rev()
                    .find_map(|p| match *p {
                        Primitive::SolidRect { rect, color, .. }
                            if color.a == 255
                                && rect.x <= cx
                                && cx <= rect.x + rect.width
                                && rect.y <= cy
                                && cy <= rect.y + rect.height =>
                        {
                            Some(color)
                        }
                        _ => None,
                    })
            })
            .unwrap_or(theme.page);
        // A link button has no box to tint. Its state is a rule under its
        // words in the label's own colour, as a link in a page has.
        let (rect, color, corner_radius) = match link_rule(runtime, scene, id) {
            Some((rule, ink)) => (rule, ink, 0.0),
            None => {
                // A halo is a thin ring of colour around a small control, not a
                // field under a row: at a row's strength it did not show.
                let color = if halo {
                    Color {
                        a: color.a.saturating_mul(2),
                        ..color
                    }
                } else {
                    color
                };
                (
                    wash,
                    crate::widgets::theme::wash_over(color, backdrop),
                    corner_radius,
                )
            }
        };
        // The new rect shifts the later primitives of this node, including the
        // colour restores of decorations already applied and any hover tooltip.
        runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            let rt = &mut *rt;
            for decoration in [&mut rt.ring, &mut rt.active, &mut rt.hover]
                .into_iter()
                .flatten()
            {
                for restore in &mut decoration.foreground {
                    if restore.owner == id && restore.index >= position {
                        restore.index += 1;
                    }
                }
                if let Some((wash_owner, pos)) = &mut decoration.background {
                    if *wash_owner == id && *pos >= position {
                        *pos += 1;
                    }
                }
            }
            if let Some(tooltip) = rt
                .hover_tooltips
                .get_mut(id)
                .filter(|tooltip| tooltip.node.is_none())
            {
                tooltip.base_primitive_end += 1;
                if position <= tooltip.background {
                    tooltip.background += 1;
                    tooltip.glyph_start += 1;
                    tooltip.glyph_end += 1;
                }
            }
        });
        scene.paint_mut(id).primitives.insert(
            position,
            Primitive::SolidRect {
                rect,
                color,
                corner_radius,
            },
        );
        (id, position)
    });

    let mut foreground = Vec::new();
    // A button keeps its label colour when the state's ink would sink into
    // its fill: a theme's dark hover ink suits a light row, not a dark key.
    let keeps_label = kind == Some(WidgetKind::Button)
        && style.foreground.is_some_and(|next| {
            button_fill(scene, id).is_some_and(|fill| {
                crate::widgets::theme::contrast_ratio(next, fill) < MIN_STATE_LABEL_CONTRAST
            })
        });
    if let Some(next) = style.foreground.filter(|_| !keeps_label) {
        foreground = runtime
            .with(|rt| rt.borrow_mut().restore_pool.pop())
            .unwrap_or_default();
        recolor_foreground(runtime, scene, id, next, background, &mut foreground);
    }

    // A keyboard ring wears a halo: a seen ring, not a cleared one (a bare field's).
    let halo = border_width == FOCUS_RING_W && style.border.is_some_and(|border| border.a > 0);
    let border_owner = style.border.map(|border| {
        // Strokes already on this owner now have the new one after them.
        retail_strokes(runtime, owner, None, FOCUS_RING_PRIMS + usize::from(halo));
        // A free-standing control or a link wears its focus ring just outside
        // its edge. Rows, tabs and options sit flush against their
        // neighbours, which would paint over an outset ring, so theirs stays
        // inside. A field's ring replaces its border, so it is not doubled.
        let flush_row = runtime.with(|rt| {
            rt.borrow()
                .handlers
                .get(id)
                .is_some_and(|handlers| handlers.flush_row)
        });
        let ring_outset = runtime.with(|rt| {
            rt.borrow()
                .handlers
                .get(id)
                .is_some_and(|handlers| handlers.ring_outset)
        });
        let outset = border_width == FOCUS_RING_W
            && ((ring_outsets(component, kind) && !flush_row) || ring_outset)
            && radio_row.is_none();
        let inset = if outset {
            -(FOCUS_RING_W + FOCUS_RING_GAP)
        } else if kind == Some(WidgetKind::Scroll) && border_width == FOCUS_RING_W {
            // A viewport's content runs to its edge: the ring steps in so it
            // does not cut through the content's outermost pixels.
            FOCUS_RING_W
        } else {
            0.0
        };
        // A slider rings its thumb, the part the arrows move, rather than a
        // box around the whole rail.
        let thumb = if kind == Some(WidgetKind::Slider) {
            scene.paint(owner).and_then(|paint| {
                let end = ordinary_primitive_end(runtime, owner, paint);
                paint.primitives[..end].iter().rev().find_map(|p| match *p {
                    Primitive::SolidRect {
                        rect,
                        corner_radius,
                        ..
                    } if rect.width > 0.0 && (rect.width - rect.height).abs() < 0.5 => {
                        Some((rect, corner_radius))
                    }
                    _ => None,
                })
            })
        } else {
            None
        };
        // A viewport is ringed at its own edge, not around whatever its
        // content happens to paint.
        let viewport = (kind == Some(WidgetKind::Scroll))
            .then(|| scene.layout(id).map(|layout| layout.rect))
            .flatten();
        let (rect, radius) = match thumb {
            Some(thumb) => thumb,
            // A radio row is ringed where it is washed: around the dot and its label,
            // inside the row, since the rows of a list sit flush.
            None if radio_row.is_some() => radio_row.unwrap_or((rect, 0.0)),
            None if viewport.is_some() => (viewport.unwrap_or(rect), 0.0),
            None if kind == Some(WidgetKind::Link) => (rect, LINK_RING_RADIUS),
            // A button that reads as a word in a line has no padding of its own: its
            // ring stands a little further out at the sides, so it does not pinch the
            // first and last letter, and takes the small rounding of a link's ring.
            None if link_button(runtime, scene, id) => (
                Rect::new(
                    rect.x - LINK_BUTTON_RING_SIDE,
                    rect.y,
                    rect.width + 2.0 * LINK_BUTTON_RING_SIDE,
                    rect.height,
                ),
                LINK_BUTTON_RING_RADIUS,
            ),
            None => (rect, surface_radius(runtime, scene, owner)),
        };
        // A square tab or row still takes the design's small rounding on
        // its ring, so focus has one shape language across controls.
        let radius = if radius == 0.0 && component == Some(InteractionComponent::Navigation) {
            theme_for(runtime, id)
                .shape
                .radius(NAV_RING_RADIUS, rect.height)
        } else {
            radius
        };
        // An outset ring of a control flush with the side of a viewport (or a
        // window frame) has no room there, and no scroll can make any: the
        // clip would cut it off. That side steps in to the clip's edge.
        let (rect, radius, inset) = if inset < 0.0 {
            clamp_ring_to_clip_sides(scene, id, rect, radius, inset)
        } else {
            (rect, radius, inset)
        };
        if halo {
            // The halo lies on the ring's far side from the control: outside an
            // outset ring, so the gap between control and ring stays the
            // ground's; inside a ring on or within the edge, between it and the
            // row's fill.
            let halo_inset = if outset {
                inset - FOCUS_HALO_W
            } else {
                inset + border_width
            };
            push_ring_stroke(
                scene.paint_mut(owner),
                rect,
                halo_inset,
                radius,
                FOCUS_HALO_W,
                focus_halo(border),
            );
        }
        push_ring_stroke(
            scene.paint_mut(owner),
            rect,
            inset,
            radius,
            border_width,
            border,
        );
        scene.mark_dirty(owner, DirtyFlags::PAINT);
        owner
    });
    Some(AppliedInteraction {
        target: id,
        border_owner,
        border_tail: 0,
        border_width,
        halo: halo && border_owner.is_some(),
        foreground,
        background,
        bounds: geometry,
        viewport: scroll_viewport(scene, id),
        clip_sides: clip_sides(scene, id),
        clip_rows: fixed_clip_rows(scene, id),
        visible: scene.is_effectively_visible(id),
    })
}

pub fn strip_hover_decoration(runtime: &Runtime, scene: &mut Scene) -> bool {
    runtime
        .with(|rt| rt.borrow_mut().hover.take())
        .is_some_and(|decoration| {
            strip_applied_interaction(runtime, scene, decoration, Layer::Hover)
        })
}

pub(crate) fn apply_hover_decoration(runtime: &Runtime, scene: &mut Scene, id: WidgetId) -> bool {
    strip_hover_decoration(runtime, scene);
    let Some(component) = styled_component(runtime, scene, id) else {
        return false;
    };
    let style = interaction_style_for(runtime, id, component, InteractionState::Hover);
    apply_hover_decoration_resolved(runtime, scene, id, style)
}

fn apply_hover_decoration_resolved(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    mut style: InteractionStyle,
) -> bool {
    // A menu row's wash is half again as strong as a control's: on the menu's
    // own surface the plain wash is the only mark of the row a click runs.
    if scene
        .a11y(id)
        .is_some_and(|a| Role::from_u16(a.role) == Role::MenuItem)
    {
        // The keyboard's row already wears this wash under its ring; a
        // second one on top would sink its text.
        let ringed =
            runtime.with(|rt| rt.borrow().ring.as_ref().map(|ring| ring.target)) == Some(id);
        if ringed {
            style.background = None;
        } else if let Some(wash) = style.background.as_mut() {
            wash.a = wash.a.saturating_add(wash.a / 2);
        }
    }
    // A link is text: a wash or box around one word reads as focus. It
    // answers hover by deepening its ink toward the body text instead.
    if scene
        .node(id)
        .is_some_and(|node| node.kind == WidgetKind::Link)
        && style.background.is_some()
    {
        let theme = theme_for(runtime, id);
        style = InteractionStyle::foreground(crate::widgets::theme::mix_color(
            theme.link_color(),
            theme.text,
            0.6,
        ));
    }
    let Some(decoration) = apply_interaction_style(runtime, scene, id, style, HOVER_BORDER_W)
    else {
        return false;
    };
    runtime.with(|rt| rt.borrow_mut().hover = Some(decoration));
    true
}

pub fn strip_active_decoration(runtime: &Runtime, scene: &mut Scene) -> bool {
    runtime
        .with(|rt| rt.borrow_mut().active.take())
        .is_some_and(|decoration| {
            strip_applied_interaction(runtime, scene, decoration, Layer::Press)
        })
}

pub(crate) fn apply_active_decoration(runtime: &Runtime, scene: &mut Scene, id: WidgetId) -> bool {
    strip_active_decoration(runtime, scene);
    let Some(component) = styled_component(runtime, scene, id) else {
        return false;
    };
    let style = interaction_style_for(runtime, id, component, InteractionState::Active);
    let Some(decoration) = apply_interaction_style(runtime, scene, id, style, ACTIVE_BORDER_W)
    else {
        return false;
    };
    runtime.with(|rt| rt.borrow_mut().active = Some(decoration));
    true
}

/// Applies or clears the retained active/pressed interaction state. This mutates
/// only primitive colors and a bounded set of decoration primitives; GPU shader
/// and pipeline state are unaffected.
pub fn set_active_interaction(
    runtime: &Runtime,
    scene: &mut Scene,
    target: Option<WidgetId>,
) -> bool {
    let mut candidate = target;
    let mut resolved = None;
    while let Some(id) = candidate {
        let enabled = scene.a11y(id).is_some_and(|a| {
            !StateFlags(a.state).contains(StateFlags::DISABLED)
                && ActionFlags(a.actions).contains(ActionFlags::FOCUS)
        });
        if enabled
            && styled_component(runtime, scene, id).is_some_and(|component| {
                interaction_style_for(runtime, id, component, InteractionState::Active)
                    != InteractionStyle::NONE
            })
        {
            resolved = Some(id);
            break;
        }
        candidate = scene.node(id).and_then(|node| node.parent);
    }
    let target = resolved;
    let current = runtime.with(|rt| rt.borrow().active.as_ref().map(|active| active.target));
    if current == target {
        return false;
    }
    // The ring is the outermost decoration, so it comes off and goes back on
    // only when it shares nodes with the press target being swapped.
    let focused = runtime
        .with(|rt| rt.borrow().ring.as_ref().map(|ring| ring.target))
        .filter(|&ring| {
            current.is_some_and(|old| shares_nodes(scene, ring, old))
                || target.is_some_and(|new| shares_nodes(scene, ring, new))
        });
    if let Some(id) = focused {
        remove_focus_ring(runtime, scene, id);
    }
    let mut changed = strip_active_decoration(runtime, scene);
    if let Some(id) = target {
        changed |= apply_active_decoration(runtime, scene, id);
    }
    if let Some(id) = focused {
        apply_focus_ring(runtime, scene, id);
    }
    changed
}

/// Hit-tests a pointer position to the top-most **content leaf** whose composited rect
/// contains it (SOUL §8.1). Scroll offsets and viewport clips follow the renderer's
/// accumulated transform, while containers remain transparent to hit-testing (they
/// carry no role and take no content input). Returns `None` before layout has run
/// (rects are empty) or on a miss. The resolved id feeds [`dispatch_click`] — the
/// pointer path that converges with the action path (§6.3).
///
/// **Overlay subtrees hit-test first** (SOUL §3.2 z-order): the renderer draws a
/// [`Scene::is_overlay`] subtree above everything after it in tree order, so the
/// pointer must resolve into it before the base content it covers — otherwise the
/// content under a dropdown's floating option list would steal its clicks.
pub fn hit_test(runtime: &Runtime, scene: &Scene, p: Point) -> Option<WidgetId> {
    fn translated_rect(rect: Rect, offset: Point) -> Rect {
        Rect::new(
            rect.x + offset.x,
            rect.y + offset.y,
            rect.width,
            rect.height,
        )
    }

    fn property_composite_state(
        scene: &Scene,
        id: WidgetId,
        mut offset: Point,
        clip: Option<Rect>,
        spare: bool,
    ) -> (Point, Option<Rect>) {
        let properties = scene.composite_properties(id);
        offset.x += properties.translation.x;
        offset.y += properties.translation.y;
        // Frame clips that spare overlays do not apply above an overlay root.
        let local_clip = properties
            .clip
            .filter(|_| !(spare && properties.clip_spares_overlays));
        let clip = match (clip, local_clip) {
            (Some(parent), Some(local)) => Some(parent.intersect(&translated_rect(local, offset))),
            (None, Some(local)) => Some(translated_rect(local, offset)),
            (parent, None) => parent,
        };
        (offset, clip)
    }

    fn child_composite_state(
        scene: &Scene,
        id: WidgetId,
        offset: Point,
        clip: Option<Rect>,
    ) -> (Point, Option<Rect>) {
        if scene.node(id).map(|node| node.kind) != Some(WidgetKind::Scroll) {
            return (offset, clip);
        }
        let scroll = scene.scroll_offset(id);
        let child_offset = Point {
            x: offset.x - scroll.x,
            y: offset.y - scroll.y,
        };
        let viewport = scene
            .layout(id)
            .map(|layout| translated_rect(layout.rect, offset))
            .filter(|rect| !rect.is_empty());
        let child_clip = match (clip, viewport) {
            (Some(parent), Some(viewport)) => Some(parent.intersect(&viewport)),
            (None, Some(viewport)) => Some(viewport),
            (parent, None) => parent,
        };
        (child_offset, child_clip)
    }

    fn contains(scene: &Scene, id: WidgetId, p: Point, offset: Point) -> bool {
        scene
            .layout(id)
            .is_some_and(|layout| translated_rect(layout.rect, offset).contains(p))
    }

    // The base-content leaf hit: children last-drawn-first (top-most wins). With
    // `skip_overlays`, overlay subtrees are invisible (they belong to the layer
    // above); without it, the same walk resolves *inside* one overlay subtree.
    #[allow(clippy::too_many_arguments)]
    fn leaf_hit(
        runtime: &Runtime,
        scene: &Scene,
        id: WidgetId,
        p: Point,
        skip_overlays: bool,
        offset: Point,
        clip: Option<Rect>,
        has_handlers: bool,
        has_rich_links: bool,
    ) -> Option<WidgetId> {
        let (offset, clip) = property_composite_state(scene, id, offset, clip, false);
        if !scene.is_visible(id) || clip.is_some_and(|clip| !clip.contains(p)) {
            return None;
        }
        if skip_overlays && scene.is_overlay(id) {
            return None;
        }
        // Nothing in this subtree reaches the point: skip it whole.
        if !translated_rect(scene.subtree_bounds(id), offset).contains(p) {
            return None;
        }
        let node = scene.node(id)?;
        let (child_offset, child_clip) = if node.kind == WidgetKind::Scroll {
            child_composite_state(scene, id, offset, clip)
        } else {
            (offset, clip)
        };
        // A wide parent narrows its children through the scene's spatial index
        // (top-most first) instead of testing each one.
        let mut candidates = SmallVec::<[WidgetId; 8]>::new();
        let local = Point {
            x: p.x - child_offset.x,
            y: p.y - child_offset.y,
        };
        if scene.child_hit_candidates(id, local, &mut candidates) {
            for c in candidates {
                if let Some(hit) = leaf_hit(
                    runtime,
                    scene,
                    c,
                    p,
                    skip_overlays,
                    child_offset,
                    child_clip,
                    has_handlers,
                    has_rich_links,
                ) {
                    return Some(hit);
                }
            }
        } else {
            for &c in node.children.iter().rev() {
                if let Some(hit) = leaf_hit(
                    runtime,
                    scene,
                    c,
                    p,
                    skip_overlays,
                    child_offset,
                    child_clip,
                    has_handlers,
                    has_rich_links,
                ) {
                    return Some(hit);
                }
            }
        }
        // A DockArea is intentionally an implicit full-surface target. Its
        // ordinary descendants still win first (so tabs remain clickable and
        // directly droppable), but otherwise its empty pane surface accepts the
        // pointer instead of requiring a visible target control.
        if has_handlers
            && contains(scene, id, p, offset)
            && runtime.with(|rt| {
                rt.borrow()
                    .handlers
                    .get(id)
                    .is_some_and(|handlers| handlers.dock.is_some())
            })
        {
            return Some(id);
        }
        // A dialog surface is a semantic container, but its empty padded areas
        // still form an opaque pointer surface. Returning it prevents a click
        // inside the panel from being mistaken for a backdrop click.
        if matches!(node.kind, WidgetKind::Dialog | WidgetKind::SpotlightCallout)
            && contains(scene, id, p, offset)
        {
            return Some(id);
        }
        if !node.kind.is_container()
            && contains(scene, id, p, offset)
            && (!has_rich_links
                || node.kind != WidgetKind::Link
                || rich_link_hit(runtime, id, p, offset))
        {
            return Some(id);
        }
        None
    }

    // A link inside rich text is hit on its glyphs' line boxes, not on the
    // union box that bounds it: a link wrapped over two lines must not claim
    // the text between them. Any other node is hit on its layout box.
    fn rich_link_hit(runtime: &Runtime, id: WidgetId, p: Point, offset: Point) -> bool {
        runtime.with(|rt| match rt.borrow().rich_links.get(id) {
            Some(link) if !link.fragments.is_empty() => link
                .fragments
                .iter()
                .any(|r| translated_rect(*r, offset).contains(p)),
            _ => true,
        })
    }
    // The overlay layer: resolve every top-level overlay at the point and keep
    // the same highest `(level, within-level order)` the renderer paints last.
    // Overlays are a sparse set, so this costs nothing in an overlay-less scene.
    // Each overlay's composite offset and clip come from its ancestor chain.
    fn overlay_hit(
        runtime: &Runtime,
        scene: &Scene,
        root: WidgetId,
        p: Point,
        min_level: u8,
        has_handlers: bool,
        has_rich_links: bool,
    ) -> Option<WidgetId> {
        let mut best: Option<((u8, u64), WidgetId)> = None;
        for id in scene.overlays() {
            let key = (scene.overlay_level(id), scene.overlay_order(id));
            if key.0 < min_level || best.as_ref().is_some_and(|(current, _)| key <= *current) {
                continue;
            }
            // Ancestors, nearest first. An overlay nested inside another is
            // composited with it and is not a top-level layer; one detached from
            // the root is not drawn at all.
            let mut chain = SmallVec::<[WidgetId; 16]>::new();
            let mut current = scene.node(id).and_then(|node| node.parent);
            let mut nested = false;
            let mut attached = id == root;
            while let Some(ancestor) = current {
                if scene.is_overlay(ancestor) {
                    nested = true;
                    break;
                }
                chain.push(ancestor);
                if ancestor == root {
                    attached = true;
                    break;
                }
                current = scene.node(ancestor).and_then(|node| node.parent);
            }
            if nested || !attached || !scene.is_effectively_visible(id) {
                continue;
            }
            let spare = scene.overlay_spares_frame_clips(id);
            let mut offset = Point::default();
            let mut clip = None;
            for &ancestor in chain.iter().rev() {
                (offset, clip) = property_composite_state(scene, ancestor, offset, clip, spare);
                (offset, clip) = child_composite_state(scene, ancestor, offset, clip);
            }
            if clip.is_some_and(|clip| !clip.contains(p)) {
                continue;
            }
            let Some(node) = scene.node(id) else { continue };
            let mut hit = nested_hit(runtime, scene, root, id, p, has_handlers, has_rich_links)
                .or_else(|| {
                    leaf_hit(
                        runtime,
                        scene,
                        id,
                        p,
                        false,
                        offset,
                        clip,
                        has_handlers,
                        has_rich_links,
                    )
                });
            // A modal dialog's layer is the backdrop target: it captures the
            // whole layer after every child has had first chance to hit.
            if hit.is_none()
                && node.kind == WidgetKind::DialogLayer
                && dialog::layer_is_modal(runtime, id)
                && scene.composited_rect(id).contains(p)
            {
                hit = Some(id);
            }
            if let Some(hit) = hit {
                best = Some((key, hit));
            }
        }
        best.map(|(_, hit)| hit)
    }
    // Overlays whose nearest overlay ancestor is `parent`, such as a dropdown
    // popup inside a dialog. The renderer draws each right after `parent`'s
    // layer, above the rest of `parent`, so they get the first chance to hit.
    // The highest `(level, order)` wins, and their own nested overlays first.
    fn nested_hit(
        runtime: &Runtime,
        scene: &Scene,
        root: WidgetId,
        parent: WidgetId,
        p: Point,
        has_handlers: bool,
        has_rich_links: bool,
    ) -> Option<WidgetId> {
        let mut best: Option<((u8, u64), WidgetId)> = None;
        for id in scene.overlays() {
            if id == parent {
                continue;
            }
            let key = (scene.overlay_level(id), scene.overlay_order(id));
            if best.as_ref().is_some_and(|(current, _)| key <= *current) {
                continue;
            }
            // Every ancestor up to the root, nearest first.
            let mut chain = SmallVec::<[WidgetId; 16]>::new();
            let mut current = scene.node(id).and_then(|node| node.parent);
            let mut nearest = None;
            let mut attached = false;
            while let Some(ancestor) = current {
                if nearest.is_none() && scene.is_overlay(ancestor) {
                    nearest = Some(ancestor);
                }
                chain.push(ancestor);
                if ancestor == root {
                    attached = true;
                    break;
                }
                current = scene.node(ancestor).and_then(|node| node.parent);
            }
            if nearest != Some(parent) || !attached || !scene.is_effectively_visible(id) {
                continue;
            }
            let spare = scene.overlay_spares_frame_clips(id);
            let mut offset = Point::default();
            let mut clip = None;
            for &ancestor in chain.iter().rev() {
                (offset, clip) = property_composite_state(scene, ancestor, offset, clip, spare);
                (offset, clip) = child_composite_state(scene, ancestor, offset, clip);
            }
            let hit = nested_hit(runtime, scene, root, id, p, has_handlers, has_rich_links)
                .or_else(|| {
                    leaf_hit(
                        runtime,
                        scene,
                        id,
                        p,
                        false,
                        offset,
                        clip,
                        has_handlers,
                        has_rich_links,
                    )
                });
            if let Some(hit) = hit {
                best = Some((key, hit));
            }
        }
        best.map(|(_, hit)| hit)
    }
    let root = scene.root()?;
    let (has_spotlights, has_dialogs, has_handlers, has_rich_links) = runtime.with(|rt| {
        let rt = rt.borrow();
        (
            !rt.spotlight_ids.is_empty(),
            !rt.dialog_layer_ids.is_empty(),
            !rt.handlers.is_empty(),
            !rt.rich_links.is_empty(),
        )
    });
    // A spotlight sits above everything, modal dialogs included. Its callout
    // takes the pointer first, then its dim takes it everywhere outside the
    // hole. Inside the hole (and with no dim) the pointer goes on to what is
    // under it, so the target stays usable.
    // What is marked to stay above the dims comes before every dim.
    if has_spotlights && spotlight::any_mounted(runtime) {
        if let Some(hit) = overlay_hit(
            runtime,
            scene,
            root,
            p,
            spotlight::EXEMPT_OVERLAY_LEVEL,
            has_handlers,
            has_rich_links,
        ) {
            return Some(hit);
        }
        for layer in spotlight::layers_front_first(runtime, scene) {
            let hit = nested_hit(runtime, scene, root, layer, p, has_handlers, has_rich_links)
                .or_else(|| {
                    leaf_hit(
                        runtime,
                        scene,
                        layer,
                        p,
                        false,
                        Point::default(),
                        None,
                        has_handlers,
                        has_rich_links,
                    )
                });
            if hit.is_some() {
                return hit;
            }
            if spotlight::swallows(runtime, layer, p) {
                return Some(layer);
            }
        }
    }

    // A focus-grabbing modal owns the entire input plane even when a modeless
    // dialog was declared later. Search only its layer; a miss inside the layer
    // is the modal backdrop target. Every sibling and lower dialog is inert.
    if has_dialogs {
        if let Some(layer) = dialog::active_modal_layer(runtime, scene) {
            let hit = nested_hit(runtime, scene, root, layer, p, has_handlers, has_rich_links)
                .or_else(|| {
                    leaf_hit(
                        runtime,
                        scene,
                        layer,
                        p,
                        false,
                        Point::default(),
                        None,
                        has_handlers,
                        has_rich_links,
                    )
                });
            if let Some(hit) = hit {
                return Some(hit);
            }
            return scene.composited_rect(layer).contains(p).then_some(layer);
        }
    }

    overlay_hit(runtime, scene, root, p, 0, has_handlers, has_rich_links).or_else(|| {
        leaf_hit(
            runtime,
            scene,
            root,
            p,
            true,
            Point::default(),
            None,
            has_handlers,
            has_rich_links,
        )
    })
}

/// Resolves the native-style pointer cursor at a logical scene position.
///
/// Dialog chrome has priority over its child label nodes, and an active dialog
/// capture keeps its move/resize cursor even if the pointer leaves the chrome.
/// For ordinary content, semantic actions are followed through ancestors so a
/// table cell correctly inherits its selectable row's pointer cursor.
pub fn cursor_at(runtime: &Runtime, scene: &Scene, p: Point) -> CursorIcon {
    cursor_at_with(runtime, scene, p, || hit_test(runtime, scene, p))
}

/// [`cursor_at`] with the hit supplied by the caller, which may have it from the
/// same pointer event already. `hit` runs only if the cursor depends on it and
/// must return the result of [`hit_test`] at `p`.
pub fn cursor_at_with(
    runtime: &Runtime,
    scene: &Scene,
    p: Point,
    hit: impl FnOnce() -> Option<WidgetId>,
) -> CursorIcon {
    if let Some(cursor) = dialog::captured_cursor(runtime) {
        return cursor;
    }
    if let Some(capture) = runtime.with(|rt| rt.borrow().drag_pointer) {
        if let Some(cursor) = splitter_cursor(runtime, capture.source) {
            return cursor;
        }
        // A moving drag holds what it carries over a target that takes it.
        // Elsewhere a clickable source's release falls back to its click,
        // and any other source's drops nothing, which the cursor says.
        if capture.active {
            if capture.hovered.is_some() {
                return CursorIcon::Grabbing;
            }
            // As the release falls back: an unselected tab's click selects
            // it wherever it lands, another control's only back over it.
            // Anywhere else a release does nothing, which the cursor says,
            // and so it does for a tab that is already selected.
            let selects_tab = scene
                .node(capture.source)
                .is_some_and(|node| node.kind == WidgetKind::Tab)
                && !scene
                    .a11y(capture.source)
                    .is_some_and(|a| StateFlags(a.state).contains(StateFlags::SELECTED));
            let clickable = runtime.with(|rt| {
                rt.borrow()
                    .handlers
                    .get(capture.source)
                    .is_some_and(|handlers| handlers.click.is_some())
            }) && (selects_tab
                || hit()
                    .is_some_and(|hit| crate::widgets::is_in_subtree(scene, hit, capture.source)));
            return if clickable {
                CursorIcon::Pointer
            } else {
                CursorIcon::NotAllowed
            };
        }
    }
    let Some(hit) = hit() else {
        return CursorIcon::Default;
    };
    if let Some(cursor) = dialog::cursor_for_hit(runtime, scene, hit, p) {
        return cursor;
    }

    let mut current = Some(hit);
    while let Some(id) = current {
        let Some(node) = scene.node(id) else {
            break;
        };
        let semantics = scene.a11y(id);
        let disabled = semantics
            .map(|a| StateFlags(a.state).contains(StateFlags::DISABLED))
            .unwrap_or(false);
        if disabled {
            // A disabled button says it will not act, as on the web.
            return if node.kind == WidgetKind::Button {
                CursorIcon::NotAllowed
            } else {
                CursorIcon::Default
            };
        }
        if let Some(cursor) = splitter_cursor(runtime, id) {
            return cursor;
        }
        let (clickable, draggable) = runtime.with(|rt| {
            let rt = rt.borrow();
            let handlers = rt.handlers.get(id);
            (
                handlers.is_some_and(|handlers| handlers.click.is_some()),
                handlers.is_some_and(|handlers| handlers.drag_start.is_some())
                    || rt.tab_reorder_items.contains_key(id),
            )
        });
        // A control that is both clickable and draggable (most notably a tab)
        // keeps the pointer cursor until its drag has actually started. Switching
        // between pointer and grab at an adjacent close button moves the native
        // cursor hotspot enough to bounce hit-testing across their shared edge.
        if clickable {
            return CursorIcon::Pointer;
        }
        if draggable {
            return CursorIcon::Grab;
        }
        match node.kind {
            WidgetKind::TextInput | WidgetKind::TextArea => return CursorIcon::Text,
            WidgetKind::Slider => return CursorIcon::EwResize,
            _ => {}
        }
        if semantics
            .map(|a| ActionFlags(a.actions).contains(ActionFlags::CLICK))
            .unwrap_or(false)
        {
            return CursorIcon::Pointer;
        }
        current = node.parent;
    }
    CursorIcon::Default
}

fn hover_target_styled(
    runtime: &Runtime,
    scene: &Scene,
    hit: Option<WidgetId>,
) -> Option<(WidgetId, InteractionStyle)> {
    let mut current = hit;
    while let Some(id) = current {
        let semantics = scene.a11y(id);
        let disabled = semantics
            .map(|a| StateFlags(a.state).contains(StateFlags::DISABLED))
            .unwrap_or(false);
        if disabled {
            return None;
        }
        let hover_style = styled_component(runtime, scene, id)
            .map(|component| interaction_style_for(runtime, id, component, InteractionState::Hover))
            .filter(|style| *style != InteractionStyle::NONE);
        if let Some(style) = hover_style {
            let hoverable = semantics
                .map(|a| {
                    let actions = ActionFlags(a.actions);
                    // A button out of the Tab order, such as a close button
                    // of a tab that takes focus one at a time, still answers
                    // the pointer.
                    actions.contains(ActionFlags::FOCUS)
                        || (matches!(Role::from_u16(a.role), Role::MenuItem | Role::Button)
                            && actions.contains(ActionFlags::CLICK))
                })
                .unwrap_or(false);
            if hoverable {
                return Some((id, style));
            }
        }
        current = scene.node(id).and_then(|node| node.parent);
    }
    None
}

#[cfg_attr(not(any(test, feature = "fuzzing")), allow(dead_code))]
pub(crate) fn hover_target_at(
    runtime: &Runtime,
    scene: &Scene,
    hit: Option<WidgetId>,
) -> Option<WidgetId> {
    hover_target_styled(runtime, scene, hit).map(|(id, _)| id)
}

/// Whether two decoration targets can touch the same nodes: a decoration stays
/// inside its target's subtree, so they can only if one target contains the other.
fn shares_nodes(scene: &Scene, a: WidgetId, b: WidgetId) -> bool {
    fn contains(scene: &Scene, ancestor: WidgetId, mut node: WidgetId) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            match scene.node(node).and_then(|node| node.parent) {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }
    contains(scene, a, b) || contains(scene, b, a)
}

pub(super) fn update_control_hover(
    runtime: &Runtime,
    scene: &mut Scene,
    hit: Option<WidgetId>,
) -> bool {
    let next_styled = hover_target_styled(runtime, scene, hit);
    let next = next_styled.map(|(id, _)| id);
    let (current, ring, active_raw) = runtime.with(|rt| {
        let rt = rt.borrow();
        (
            rt.hover.as_ref().map(|hover| hover.target),
            rt.ring.as_ref().map(|ring| ring.target),
            rt.active.as_ref().map(|active| active.target),
        )
    });
    if current == next {
        return false;
    }

    // Only the hover decoration changes. The press and focus decorations are
    // touched just when they share nodes with the old or new hover target, where
    // they have to come off and go back on above the new one (stack order:
    // hover, press, focus ring).
    let overlaps = |target: WidgetId| {
        current.is_some_and(|old| shares_nodes(scene, target, old))
            || next.is_some_and(|new| shares_nodes(scene, target, new))
    };
    let active = active_raw.filter(|&target| overlaps(target));
    // A press that comes off and goes back on lands above the focus ring, so
    // a ring that shares nodes with that press (a link inside a pressed scroll
    // view) has to come off and go back on above it too.
    let focused_ring = ring.filter(|&target| {
        overlaps(target) || active.is_some_and(|pressed| shares_nodes(scene, target, pressed))
    });
    if let Some(id) = focused_ring {
        remove_focus_ring(runtime, scene, id);
    }
    if active.is_some() {
        strip_active_decoration(runtime, scene);
    }
    let mut changed = strip_hover_decoration(runtime, scene);
    if let Some((id, style)) = next_styled {
        changed |= apply_hover_decoration_resolved(runtime, scene, id, style);
    }
    if let Some(id) = active {
        changed |= apply_active_decoration(runtime, scene, id);
    }
    // Keep the stronger keyboard-focus indicator above the hover wash when both
    // states apply to the same control.
    if let Some(id) = focused_ring {
        apply_focus_ring(runtime, scene, id);
    }
    changed
}

/// Reveals or hides pointer feedback, proximity UI such as [`DragHandle`]s, and
/// hover tooltips, and tells [`HoverWithin`] areas. Returns `true` when paint
/// changed or an area's handler ran, so a frame is due.
pub fn update_pointer_proximity(runtime: &Runtime, scene: &mut Scene, point: Point) -> bool {
    let hit = hit_test(runtime, scene, point);
    update_pointer_proximity_hit(runtime, scene, point, hit)
}

/// [`update_pointer_proximity`] for a caller that already resolved [`hit_test`] at
/// `point`. Hover decoration is paint-only, so the hit stays valid for the cursor
/// lookup that follows.
pub fn update_pointer_proximity_hit(
    runtime: &Runtime,
    scene: &mut Scene,
    point: Point,
    hit: Option<WidgetId>,
) -> bool {
    update_pointer_proximity_held(runtime, scene, point, hit, false)
}

/// [`update_pointer_proximity_hit`] for a pointer the keyboard has taken
/// hover from: with `held`, tooltips stay hidden under the resting pointer
/// too, so a label left by the mouse does not cover what the keys move to.
pub fn update_pointer_proximity_held(
    runtime: &Runtime,
    scene: &mut Scene,
    point: Point,
    hit: Option<WidgetId>,
    held: bool,
) -> bool {
    update_pointer_state(runtime, scene, point, hit, held, true)
}

/// [`update_pointer_proximity_held`] for a pointer that did not move: layout
/// changed under it. Hover and proximity follow the content, a shown tooltip
/// stays or goes with its control, but no tooltip comes up. As in a browser,
/// a tooltip appears for a pointer that arrives or moves, not because
/// the page changed beneath it.
pub fn refresh_pointer_hover(
    runtime: &Runtime,
    scene: &mut Scene,
    point: Point,
    hit: Option<WidgetId>,
    held: bool,
) -> bool {
    update_pointer_state(runtime, scene, point, hit, held, false)
}

fn update_pointer_state(
    runtime: &Runtime,
    scene: &mut Scene,
    point: Point,
    hit: Option<WidgetId>,
    held: bool,
    may_show_tooltips: bool,
) -> bool {
    // While something is dragged, controls under the pointer neither light
    // up nor show tooltips: only drop targets answer, with their preview.
    let (dragging, has_proximity_or_tooltips, has_hover_within) = runtime.with(|rt| {
        let rt = rt.borrow();
        (
            rt.drag_pointer.is_some_and(|c| c.active),
            !rt.proximity_ids.is_empty() || !rt.tooltip_ids.is_empty(),
            !rt.hover_within_ids.is_empty(),
        )
    });
    let control_changed = update_control_hover(runtime, scene, hit.filter(|_| !dragging));
    let proximity_changed = if has_proximity_or_tooltips {
        runtime.with(|registry| {
            let mut registry = registry.borrow_mut();
            let registry = &mut *registry;
            let captured_source = registry.drag_pointer.map(|capture| capture.source);
            let ring = registry.ring.as_ref().map(|ring| ring.target);
            let mut changed = false;
            for &id in &registry.proximity_ids {
                let Some(reveal) = registry.proximity_reveals.get_mut(id) else {
                    continue;
                };
                let Some(rect) = scene.layout(id).map(|layout| layout.rect) else {
                    continue;
                };
                let distance = reveal.distance;
                let near = point.x >= rect.x - distance
                    && point.x <= rect.right() + distance
                    && point.y >= rect.y - distance
                    && point.y <= rect.bottom() + distance;
                let visible = near || captured_source == Some(id);
                if visible != reveal.visible {
                    reveal.visible = visible;
                    emit_drag_handle(runtime, scene, id, visible);
                    scene.mark_dirty(id, DirtyFlags::PAINT);
                    changed = true;
                }
            }
            for &id in &registry.tooltip_ids {
                // A drop tip shows only for a drag, which shows and hides it.
                if registry.drop_tips.contains_key(id) {
                    continue;
                }
                let Some(tooltip) = registry.hover_tooltips.get_mut(id) else {
                    continue;
                };
                // The rect as drawn: a page scrolled under the pointer moves the
                // control without moving its layout box.
                let rect = scene.composited_rect(id);
                let own_menu_open =
                    crate::widgets::context_menu::context_menu_open_for(runtime, id);
                let allowed = match (registry.tooltip_when.get(id), registry.window) {
                    (Some(query), Some(window)) => query.matches(window),
                    _ => true,
                };
                // A cut label under the keyboard focus ring stays shown wherever
                // the pointer goes.
                // A floating tooltip is not cut with its host, so it goes
                // when the host scrolls out of view.
                let focused = tooltip.on_focus
                    && ring == Some(id)
                    && (tooltip.node.is_none() || !rect.is_empty());
                let visible = allowed
                    && !dragging
                    && !own_menu_open
                    && (focused
                        || (!held
                            && (may_show_tooltips || tooltip.visible)
                            && rect.contains(point)
                            && uncovered(scene, id, hit)));
                // Layout placed it against where the host was drawn then; a
                // scroll since has moved the host without a layout.
                if visible && tooltip.node.is_some() {
                    crate::widgets::place_hover_tooltip(scene, id, tooltip, registry.window);
                }
                changed |= show_tooltip(scene, id, tooltip, visible);
            }
            changed
        })
    } else {
        false
    };
    // A handler changes the app's own state, and the app shows that on the
    // next frame: an area the pointer entered or left wants one.
    let within_changed = if has_hover_within {
        report_hover_within(runtime, scene, point, hit)
    } else {
        false
    };
    control_changed | proximity_changed | within_changed
}

/// Tells an area whether the pointer is inside it. Wrap any view, a
/// [`Row`], [`Column`] or [`Stack`] included:
/// `HoverWithin::new(row).on_change(|inside| ..)`.
///
/// The area is the wrapped view's box as drawn. The wrapper adds no node and
/// takes no part in hit testing, so the controls inside keep their own hover,
/// tooltips and clicks, and the pointer on a child still counts as inside.
/// A dialog or menu drawn over the area ends the hover, and so does the
/// pointer leaving the window. A view removed while the pointer is inside it
/// gets no last call. The pointer update that runs a handler asks for a
/// frame, so what the handler changed shows at once.
pub struct HoverWithin {
    child: Box<dyn View>,
    on_change: Option<Box<dyn FnMut(bool) + 'static>>,
}

impl HoverWithin {
    pub fn new(child: impl View) -> HoverWithin {
        HoverWithin {
            child: Box::new(child),
            on_change: None,
        }
    }

    /// Called with `true` when the pointer comes inside the area and with
    /// `false` when it leaves, once per change.
    pub fn on_change(mut self, f: impl FnMut(bool) + 'static) -> HoverWithin {
        self.on_change = Some(Box::new(f));
        self
    }
}

impl View for HoverWithin {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let HoverWithin { child, on_change } = *self;
        let id = child.build(ctx, parent);
        ctx.runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            let state = HoverWithinState {
                inside: false,
                on_change,
            };
            if rt.hover_within.insert(id, state).is_none() {
                rt.hover_within_ids.push(id);
            }
        });
        id
    }
}

/// Whether the pointer is inside the [`HoverWithin`] area whose root is `id`,
/// as of the last pointer update.
pub fn pointer_within(runtime: &Runtime, id: WidgetId) -> bool {
    runtime.with(|rt| rt.borrow().hover_within.get(id).is_some_and(|s| s.inside))
}

/// Runs the handlers of the [`HoverWithin`] areas the pointer entered or left.
/// Returns whether any area changed.
fn report_hover_within(
    runtime: &Runtime,
    scene: &Scene,
    point: Point,
    hit: Option<WidgetId>,
) -> bool {
    let changed: Vec<(WidgetId, bool)> = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let rt = &mut *rt;
        let mut changed = Vec::new();
        for &id in &rt.hover_within_ids {
            let Some(state) = rt.hover_within.get_mut(id) else {
                continue;
            };
            let inside = scene.composited_rect(id).contains(point) && uncovered(scene, id, hit);
            if inside != state.inside {
                state.inside = inside;
                changed.push((id, inside));
            }
        }
        changed
    });
    let any = !changed.is_empty();
    for (id, inside) in changed {
        let handler = runtime.with(|rt| {
            rt.borrow_mut()
                .hover_within
                .get_mut(id)
                .and_then(|state| state.on_change.take())
        });
        let Some(mut handler) = handler else { continue };
        handler(inside);
        runtime.with(|rt| {
            if let Some(state) = rt.borrow_mut().hover_within.get_mut(id) {
                state.on_change.get_or_insert(handler);
            }
        });
    }
    any
}

/// Tells an area whether keyboard focus is on something inside it. Wrap any
/// view: `FocusWithin::new(row).on_change(|inside| ..)`.
///
/// The area is the wrapped view's subtree, its own root included. The wrapper
/// adds no node. The handler runs with `true` when focus comes to a
/// descendant from outside and with `false` when it leaves, once per change;
/// focus that moves between two descendants reports nothing. Pointer focus
/// counts like keyboard focus. A view removed while it holds focus gets no
/// last call, and an area built around a node that already has focus hears
/// of it at the next focus change.
pub struct FocusWithin {
    child: Box<dyn View>,
    on_change: Option<Box<dyn FnMut(bool) + 'static>>,
}

impl FocusWithin {
    pub fn new(child: impl View) -> FocusWithin {
        FocusWithin {
            child: Box::new(child),
            on_change: None,
        }
    }

    /// Called with `true` when focus comes inside the area and with `false`
    /// when it leaves, once per change.
    pub fn on_change(mut self, f: impl FnMut(bool) + 'static) -> FocusWithin {
        self.on_change = Some(Box::new(f));
        self
    }
}

impl View for FocusWithin {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let FocusWithin { child, on_change } = *self;
        let id = child.build(ctx, parent);
        ctx.runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            let state = FocusWithinState {
                inside: false,
                on_change,
            };
            if rt.focus_within.insert(id, state).is_none() {
                rt.focus_within_ids.push(id);
            }
        });
        id
    }
}

/// Whether keyboard focus is inside the [`FocusWithin`] area whose root is
/// `id`, as of the last focus change.
pub fn focus_within(runtime: &Runtime, id: WidgetId) -> bool {
    runtime.with(|rt| rt.borrow().focus_within.get(id).is_some_and(|s| s.inside))
}

/// Runs the handlers of the [`FocusWithin`] areas focus entered or left.
/// Called after every focus change.
pub(crate) fn report_focus_within(runtime: &Runtime, scene: &Scene) {
    let focused = schnellui::a11y::focused(scene);
    let changed: Vec<(WidgetId, bool)> = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let rt = &mut *rt;
        let mut changed = Vec::new();
        for &id in &rt.focus_within_ids {
            let Some(state) = rt.focus_within.get_mut(id) else {
                continue;
            };
            let inside = focused.is_some_and(|focused| {
                std::iter::successors(Some(focused), |n| {
                    scene.node(*n).and_then(|node| node.parent)
                })
                .any(|n| n == id)
            });
            if inside != state.inside {
                state.inside = inside;
                changed.push((id, inside));
            }
        }
        changed
    });
    for (id, inside) in changed {
        let handler = runtime.with(|rt| {
            rt.borrow_mut()
                .focus_within
                .get_mut(id)
                .and_then(|state| state.on_change.take())
        });
        let Some(mut handler) = handler else { continue };
        handler(inside);
        runtime.with(|rt| {
            if let Some(state) = rt.borrow_mut().focus_within.get_mut(id) {
                state.on_change.get_or_insert(handler);
            }
        });
    }
}

/// Whether the pointer that hit `hit` is on `id` rather than on a layer
/// painted over it, such as an open dropdown list or a dialog. Each node
/// belongs to its outermost overlay, or to the page below every overlay;
/// `id` is covered when the hit belongs to a layer drawn above its own.
fn uncovered(scene: &Scene, id: WidgetId, hit: Option<WidgetId>) -> bool {
    let Some(hit) = hit else { return true };
    let layer = |node: WidgetId| {
        std::iter::successors(Some(node), |n| scene.node(*n).and_then(|node| node.parent))
            .filter(|n| scene.is_overlay(*n))
            .last()
            .map(|n| (scene.overlay_level(n), scene.overlay_order(n)))
    };
    layer(hit) <= layer(id)
}

/// Hides `id`'s hover tooltip, if it has one. Returns whether paint changed.
pub fn hide_hover_tooltip(runtime: &Runtime, scene: &mut Scene, id: WidgetId) -> bool {
    runtime.with(|registry| {
        registry
            .borrow_mut()
            .hover_tooltips
            .get_mut(id)
            .is_some_and(|tooltip| show_tooltip(scene, id, tooltip, false))
    })
}

/// The words of `id`'s hover tooltip, if it has one.
pub fn hover_tooltip_label(runtime: &Runtime, id: WidgetId) -> Option<String> {
    runtime.with(|registry| {
        let registry = registry.borrow();
        // A forgotten tooltip leaves its label's buffer behind.
        registry.hover_tooltips.get(id)?;
        registry.tooltip_labels.get(id).cloned()
    })
}

/// Hides every shown hover tooltip. Returns whether paint changed.
pub fn hide_hover_tooltips(runtime: &Runtime, scene: &mut Scene) -> bool {
    runtime.with(|registry| {
        let mut registry = registry.borrow_mut();
        let registry = &mut *registry;
        let ring = registry.ring.as_ref().map(|ring| ring.target);
        let mut changed = false;
        for &id in &registry.tooltip_ids {
            if let Some(tooltip) = registry.hover_tooltips.get_mut(id) {
                // The keys brought this one up, not the pointer.
                if tooltip.on_focus && ring == Some(id) {
                    continue;
                }
                changed |= show_tooltip(scene, id, tooltip, false);
            }
        }
        changed
    })
}

/// Shows or hides one tooltip by recolouring its retained primitives.
pub(super) fn show_tooltip(
    scene: &mut Scene,
    id: WidgetId,
    tooltip: &mut crate::widgets::HoverTooltipState,
    visible: bool,
) -> bool {
    if visible == tooltip.visible {
        return false;
    }
    tooltip.visible = visible;
    let painted = tooltip.node.unwrap_or(id);
    if let Some(Primitive::SolidRect { color, .. }) = scene
        .paint_mut(painted)
        .primitives
        .get_mut(tooltip.background)
    {
        *color = if visible {
            tooltip.background_color
        } else {
            Color::TRANSPARENT
        };
    }
    let pd = scene.paint_mut(id);
    for (index, shown) in tooltip.highlights.iter().flatten() {
        if let Some(Primitive::SolidRect { color, .. } | Primitive::StrokeRect { color, .. }) =
            pd.primitives.get_mut(*index)
        {
            *color = if visible { *shown } else { Color::TRANSPARENT };
        }
    }
    let pd = scene.paint_mut(painted);
    for primitive in &mut pd.primitives[tooltip.glyph_start..tooltip.glyph_end] {
        if let Primitive::GlyphQuad { color, .. } = primitive {
            *color = if visible {
                tooltip.text_color
            } else {
                Color::TRANSPARENT
            };
        }
    }
    // A tooltip that flipped below its host lies over the control below, which
    // is often a tooltip host too, at the same overlay level and later in order.
    // Raising the shown one keeps its label on top of every peer.
    if visible {
        scene.bring_overlay_to_front(painted);
    }
    if let Some(node) = tooltip.node {
        scene.set_visible(node, visible);
    }
    // Only the tooltip's host is repainted: it is an overlay whose
    // retained instances already cover the label past its layout box.
    scene.mark_dirty(id, DirtyFlags::PAINT);
    true
}
