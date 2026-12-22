//! Checks over the retained interaction records, for the fuzzing
//! harness in `schnellui::testing::fuzz`. They look at runtime state the
//! public API does not expose, so they live next to it.

use super::*;

/// Takes every decoration off and lays it again on the same targets, and
/// reports the first node whose paint differs. Decorations are sized from the
/// paint they sit on, so a difference means one went stale: it kept the size
/// or place of paint that has since moved or grown.
pub(crate) fn decoration_relay_diff(runtime: &Runtime, scene: &mut Scene) -> Option<String> {
    let (ring, active, hover) = runtime.with(|rt| {
        let rt = rt.borrow();
        (
            rt.ring.as_ref().map(|d| d.target),
            rt.active.as_ref().map(|d| d.target),
            rt.hover.as_ref().map(|d| d.target),
        )
    });
    if ring.is_none() && active.is_none() && hover.is_none() {
        return None;
    }
    let mut ids = Vec::new();
    let mut stack: Vec<WidgetId> = scene.root().into_iter().collect();
    while let Some(id) = stack.pop() {
        ids.push(id);
        if let Some(node) = scene.node(id) {
            stack.extend(node.children.iter().copied());
        }
    }
    let before: Vec<_> = ids
        .iter()
        .map(|id| scene.paint(*id).map(|p| p.primitives.clone()))
        .collect();
    if let Some(id) = ring {
        remove_focus_ring(runtime, scene, id);
    }
    strip_active_decoration(runtime, scene);
    strip_hover_decoration(runtime, scene);
    if let Some(id) = hover {
        apply_hover_decoration(runtime, scene, id);
    }
    if let Some(id) = active {
        apply_active_decoration(runtime, scene, id);
    }
    if let Some(id) = ring {
        apply_focus_ring(runtime, scene, id);
    }
    for (id, old) in ids.iter().zip(before) {
        let new = scene.paint(*id).map(|p| p.primitives.clone());
        // A hidden node paints nothing, and its decoration waits for it to
        // show again before it is laid for where it shows.
        if !scene.is_effectively_visible(*id) {
            continue;
        }
        // Geometry only: a wash is tinted against the fill under it, and a
        // selection that changes that fill while hovered retints on relay.
        let shape = |prims: &Vec<Primitive>| -> Vec<Primitive> {
            prims
                .iter()
                .map(|p| {
                    let mut p = *p;
                    match &mut p {
                        Primitive::SolidRect { color, .. }
                        | Primitive::StrokeRect { color, .. }
                        | Primitive::GlyphQuad { color, .. }
                        | Primitive::Line { color, .. } => *color = Color::TRANSPARENT,
                        Primitive::ImageQuad { tint, .. } => *tint = Color::TRANSPARENT,
                    }
                    p
                })
                .collect()
        };
        let same = match (&old, &new) {
            (Some(a), Some(b)) => same_shape(&shape(a), &shape(b)),
            (None, Some(b)) | (Some(b), None) => b.is_empty(),
            (None, None) => true,
        };
        if !same {
            let old = old.unwrap_or_default();
            let new = new.unwrap_or_default();
            let mut lines = String::new();
            for i in 0..old.len().max(new.len()) {
                if old.get(i) != new.get(i) {
                    lines.push_str(&format!(
                        "  [{i}] shown   {:?}\n      relaid  {:?}\n",
                        old.get(i),
                        new.get(i)
                    ));
                }
            }
            return Some(format!(
                "{id:?} {:?} (ring {ring:?} press {active:?} hover {hover:?})\n{lines}",
                scene.node(*id).map(|n| n.kind)
            ));
        }
    }
    None
}

/// Whether two runs of primitives are the same shape, to within the float
/// noise two ways of adding up the same layout leave (a ten-thousandth of a
/// pixel), which nobody can see.
fn same_shape(a: &[Primitive], b: &[Primitive]) -> bool {
    const NOISE: f32 = 0.01;
    // The geometry a primitive draws at, as numbers; the rest of it, with
    // that geometry zeroed, must match exactly.
    fn split(p: &Primitive) -> (Primitive, [f32; 6]) {
        let mut rest = *p;
        let mut g = [0.0; 6];
        let rect = |r: &mut Rect, g: &mut [f32]| {
            g[..4].copy_from_slice(&[r.x, r.y, r.width, r.height]);
            *r = Rect::ZERO;
        };
        match &mut rest {
            Primitive::SolidRect { rect: r, .. }
            | Primitive::GlyphQuad { rect: r, .. }
            | Primitive::ImageQuad { rect: r, .. } => rect(r, &mut g),
            Primitive::StrokeRect { rect: r, width, .. } => {
                rect(r, &mut g);
                g[4] = std::mem::take(width);
            }
            Primitive::Line {
                from, to, width, ..
            } => {
                g = [from.x, from.y, to.x, to.y, std::mem::take(width), 0.0];
                *from = Point::default();
                *to = Point::default();
            }
        }
        (rest, g)
    }
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            let ((rx, gx), (ry, gy)) = (split(x), split(y));
            rx == ry && gx.iter().zip(gy).all(|(p, q)| (p - q).abs() <= NOISE)
        })
}

/// Checks that every applied hover, press and focus decoration still finds
/// its primitives: the wash is a solid rect, the stroke sits where its tail
/// says, and every recoloured primitive exists. A repaint that dropped a
/// decoration without forgetting its record fails here.
pub(crate) fn decoration_faults(runtime: &Runtime, scene: &Scene) -> Option<String> {
    runtime.with(|rt| {
        let rt = rt.borrow();
        for (name, decoration) in [("ring", &rt.ring), ("press", &rt.active), ("hover", &rt.hover)] {
            let Some(d) = decoration else { continue };
            if scene.node(d.target).is_none() {
                return Some(format!("{name} decorates dead node {:?}", d.target));
            }
            if let Some((owner, position)) = d.background {
                let ok = scene.paint(owner).is_some_and(|p| {
                    matches!(p.primitives.get(position), Some(Primitive::SolidRect { .. }))
                });
                if !ok {
                    return Some(format!(
                        "{name} wash of {:?} lost: {owner:?}[{position}] is {:?}",
                        d.target,
                        scene.paint(owner).and_then(|p| p.primitives.get(position))
                    ));
                }
            }
            if let Some(owner) = d.border_owner {
                let ok = scene.paint(owner).is_some_and(|p| {
                    p.primitives
                        .len()
                        .checked_sub(d.border_tail + FOCUS_RING_PRIMS)
                        .is_some_and(|start| {
                            matches!(p.primitives[start], Primitive::StrokeRect { width, .. } if width == d.border_width)
                        })
                });
                if !ok {
                    return Some(format!(
                        "{name} stroke of {:?} lost on {owner:?} (tail {})",
                        d.target, d.border_tail
                    ));
                }
            }
            for restore in &d.foreground {
                let ok = scene
                    .paint(restore.owner)
                    .is_some_and(|p| restore.index < p.primitives.len());
                if !ok {
                    return Some(format!(
                        "{name} recolour of {:?} points past {:?}[{}]",
                        d.target, restore.owner, restore.index
                    ));
                }
            }
        }
        None
    })
}

/// Where the pointer rests, the hover decoration belongs on the control under
/// it (none while the keyboard holds hover). Content that scrolled, appeared
/// or moved under a still pointer leaves the wash on whatever it was
/// on before, unless the host brings hover up to date.
pub(crate) fn hover_disagrees(
    runtime: &Runtime,
    scene: &Scene,
    pointer: Point,
    keyboard_holds: bool,
) -> Option<String> {
    let hit = hit_test(runtime, scene, pointer);
    let expected = if keyboard_holds {
        None
    } else {
        hover_target_at(runtime, scene, hit)
    };
    let (shown, ring) = runtime.with(|rt| {
        let rt = rt.borrow();
        (
            rt.hover.as_ref().map(|hover| hover.target),
            rt.ring.as_ref().map(|ring| ring.target),
        )
    });
    // The keyboard's row of an open menu wears the hover wash under its ring
    // already, so the pointer resting on it lays no hover of its own.
    let ringed_row = expected.is_some_and(|id| {
        ring == Some(id)
            && scene
                .a11y(id)
                .is_some_and(|a| Role::from_u16(a.role) == Role::MenuItem)
    });
    if ringed_row && shown.is_none() {
        return None;
    }
    (expected != shown).then(|| {
        format!(
            "pointer at {pointer:?} is over {hit:?}: hover belongs on {expected:?} ({:?}) but is on {shown:?} ({:?})",
            expected.and_then(|id| scene.node(id)).map(|n| n.kind),
            shown.and_then(|id| scene.node(id)).map(|n| n.kind),
        )
    })
}

/// Visible tooltips, and floating layers such as dialogs, dropdown popups
/// and context menus, must sit inside the window (`view`) when they fit in it.
pub(crate) fn placement_faults(runtime: &Runtime, scene: &Scene, view: Rect) -> Option<String> {
    let root = scene.root()?;
    // Placement keeps a small margin from the window edge, so a layer only
    // counts as fitting when it fits with that margin on both sides.
    let room = 2.0 * TOOLTIP_VIEWPORT_MARGIN;
    let inside = |r: Rect| {
        (r.width > view.width - room || (r.x >= view.x - 0.5 && r.right() <= view.right() + 0.5))
            && (r.height > view.height - room
                || (r.y >= view.y - 0.5 && r.bottom() <= view.bottom() + 0.5))
    };
    let tooltips: Vec<(WidgetId, HoverTooltipState)> = runtime.with(|rt| {
        let rt = rt.borrow();
        rt.tooltip_ids
            .iter()
            .filter_map(|id| rt.hover_tooltips.get(*id).map(|t| (*id, *t)))
            .collect()
    });
    for (id, t) in tooltips {
        if !t.visible || scene.node(id).is_none() {
            continue;
        }
        if let Some(Primitive::SolidRect { rect, .. }) = scene
            .paint(t.node.unwrap_or(id))
            .and_then(|p| p.primitives.get(t.background))
        {
            if !inside(*rect) {
                return Some(format!(
                    "tooltip of {id:?} at {rect:?} leaves window {view:?}"
                ));
            }
        }
    }
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(node) = scene.node(id) else { continue };
        stack.extend(node.children.iter().copied());
        // A dock area's drop zones and their chips lie over the area itself
        // and go where it goes, past the window too when the window is
        // smaller than the area; nothing places them.
        let dock_zone = matches!(
            scene.overlay_level(id),
            super::layout::ZONE_PREVIEW_OVERLAY_LEVEL | super::layout::ZONE_LABEL_OVERLAY_LEVEL
        );
        if id == root
            || !scene.is_overlay(id)
            || !scene.is_visible(id)
            || scene.overlay_level(id) == TOOLTIP_OVERLAY_LEVEL
            || dock_zone
        {
            continue;
        }
        let Some(rect) = scene.layout(id).map(|l| l.rect) else {
            continue;
        };
        if rect.width <= 0.0 || rect.height <= 0.0 {
            continue;
        }
        // A layer scoped to content inside a scroll view moves with that
        // content, so it only has to stay within what scrolling reaches.
        let scrolled_content = std::iter::successors(scene.node(id).and_then(|n| n.parent), |p| {
            scene.node(*p).and_then(|n| n.parent)
        })
        .find(|p| scene.node(*p).is_some_and(|n| n.kind == WidgetKind::Scroll))
        .and_then(|scroll| scene.node(scroll)?.children.first().copied())
        .and_then(|content| scene.layout(content).map(|l| l.rect));
        let within = |outer: Rect| {
            rect.x >= outer.x - 0.5
                && rect.right() <= outer.right() + 0.5
                && rect.y >= outer.y - 0.5
                && rect.bottom() <= outer.bottom() + 0.5
        };
        let parent = scene
            .node(id)
            .and_then(|n| n.parent)
            .and_then(|p| scene.layout(p))
            .map(|l| l.rect);
        let placed = match (scrolled_content, parent) {
            (Some(content), Some(parent)) if within(parent) => within(content),
            _ => inside(rect),
        };
        if !placed {
            return Some(format!(
                "overlay {id:?} {:?} {:?} at {rect:?} leaves window {view:?}",
                node.kind,
                scene.a11y(id).and_then(|a| a.name.clone())
            ));
        }
    }
    None
}
