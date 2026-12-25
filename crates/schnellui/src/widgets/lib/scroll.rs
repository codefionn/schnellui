use super::*;

#[derive(Clone, Copy)]
pub struct ScrollMetrics {
    pub viewport: Rect,
    pub content_height: f32,
    pub max_offset: f32,
    pub offset: f32,
}

/// Overflow below this many logical pixels is layout rounding, not content:
/// a viewport sized to its child can come out an f32 ulp short of it, and
/// that must not draw a scrollbar or take a wheel tick.
const SUB_PIXEL_OVERFLOW: f32 = 0.5;

pub fn scroll_metrics(scene: &Scene, id: WidgetId) -> Option<ScrollMetrics> {
    if !matches!(scene.node(id), Some(node) if node.kind == WidgetKind::Scroll) {
        return None;
    }
    let viewport = scene.layout(id)?.rect;
    if viewport.is_empty() {
        return None;
    }
    let mut max_bottom = viewport.y;
    for &child in &scene.node(id)?.children {
        if let Some(layout) = scene.layout(child) {
            max_bottom = max_bottom.max(layout.rect.bottom());
        }
    }
    let content_height = (max_bottom - viewport.y).max(0.0);
    let overflow = content_height - viewport.height;
    let max_offset = if overflow < SUB_PIXEL_OVERFLOW {
        0.0
    } else {
        overflow
    };
    Some(ScrollMetrics {
        viewport,
        content_height,
        max_offset,
        offset: scene.scroll_offset(id).y.clamp(0.0, max_offset),
    })
}

pub fn scrollbar_rects(metrics: ScrollMetrics) -> Option<(Rect, Rect)> {
    if metrics.max_offset <= 0.0 || metrics.viewport.height <= 2.0 * SCROLLBAR_INSET {
        return None;
    }
    let track = Rect::new(
        metrics.viewport.right() - SCROLLBAR_WIDTH - SCROLLBAR_INSET,
        metrics.viewport.y + SCROLLBAR_INSET,
        SCROLLBAR_WIDTH,
        (metrics.viewport.height - 2.0 * SCROLLBAR_INSET).max(0.0),
    );
    let thumb_height = (track.height * metrics.viewport.height / metrics.content_height)
        .clamp(SCROLLBAR_MIN_THUMB.min(track.height), track.height);
    let travel = (track.height - thumb_height).max(0.0);
    let progress = if metrics.max_offset > 0.0 {
        metrics.offset / metrics.max_offset
    } else {
        0.0
    };
    let thumb = Rect::new(
        track.x,
        track.y + travel * progress,
        track.width,
        thumb_height,
    );
    Some((track, thumb))
}

/// How far the painted thumb stays inside its track on each side. The
/// pointer still grabs the whole track width; only the drawn bar is slimmer,
/// so it does not outweigh the content beside it.
pub(crate) const THUMB_PAINT_INSET: f32 = 2.0;

/// The part of `thumb` that is drawn.
pub(crate) fn thumb_paint(thumb: Rect) -> Rect {
    Rect::new(
        thumb.x + THUMB_PAINT_INSET,
        thumb.y,
        (thumb.width - 2.0 * THUMB_PAINT_INSET).max(1.0),
        thumb.height,
    )
}

/// Strongest alpha of an edge fade, right at the edge.
const EDGE_FADE_PEAK: f32 = 0.92;

/// One pixel row per strip: a fade in steps this small shows no bands.
const EDGE_FADE_STEP: f32 = 1.0;

/// Which edges of a viewport have content beyond them, as `(top, bottom)`
/// distances in logical pixels. Zero at an edge that is at rest.
pub fn scroll_edge_distances(scene: &Scene, id: WidgetId) -> Option<(f32, f32)> {
    let metrics = scroll_metrics(scene, id)?;
    Some((
        metrics.offset,
        (metrics.max_offset - metrics.offset).max(0.0),
    ))
}

/// Pushes the strips of an edge fade: `ground` laid over the content, strongest
/// at the edge and gone `height` pixels in. An edge draws only while content
/// lies beyond it, and comes in with the distance scrolled.
fn edge_fade_strips(
    out: &mut SmallVec<[Primitive; 2]>,
    metrics: ScrollMetrics,
    right: f32,
    ground: Color,
    height: f32,
) {
    let viewport = metrics.viewport;
    let height = height.min(viewport.height * 0.25);
    let width = (right - viewport.x).max(0.0);
    if height < EDGE_FADE_STEP || width <= 0.0 {
        return;
    }
    let steps = (height / EDGE_FADE_STEP).floor() as usize;
    let beyond = [
        (metrics.offset, true),
        ((metrics.max_offset - metrics.offset).max(0.0), false),
    ];
    for (distance, top) in beyond {
        // Under half a pixel is rounding, not content.
        if distance < 0.5 {
            continue;
        }
        let reach = (distance / height).min(1.0);
        for step in 0..steps {
            // Squared falloff: most of the strip is nearly clear, so text a few
            // pixels from the edge still reads.
            let left = 1.0 - (step as f32 + 0.5) / steps as f32;
            let alpha = EDGE_FADE_PEAK * reach * left * left;
            let alpha = (alpha * f32::from(ground.a)).round() as u8;
            if alpha == 0 {
                continue;
            }
            let offset = step as f32 * EDGE_FADE_STEP;
            let y = if top {
                viewport.y + offset
            } else {
                viewport.bottom() - offset - EDGE_FADE_STEP
            };
            out.push(Primitive::SolidRect {
                rect: Rect::new(viewport.x, y, width, EDGE_FADE_STEP),
                color: Color { a: alpha, ..ground },
                corner_radius: 0.0,
            });
        }
    }
}

/// Re-emits optional scroll chrome from final layout geometry. Scrollbar paint is
/// attached to the viewport node and composited after its descendants by the WGPU
/// renderer, so it stays fixed while content moves underneath it.
pub fn emit_scrollbar_paint(runtime: &Runtime, scene: &mut Scene, id: WidgetId) -> bool {
    let (enabled, fade) = runtime.with(|rt| {
        rt.borrow()
            .scrolls
            .get(id)
            .map_or((false, None), |state| (state.scrollbar, state.edge_fade))
    });
    let metrics = scroll_metrics(scene, id);
    let rects = enabled.then(|| metrics.and_then(scrollbar_rects)).flatten();
    let mut chrome: SmallVec<[Primitive; 2]> = SmallVec::new();
    if let (Some((ground, height)), Some(metrics)) = (fade, metrics) {
        // The fade stops short of the bar's strip.
        let right = rects.map_or(metrics.viewport.right(), |(track, _)| {
            track.x - SCROLLBAR_INSET
        });
        edge_fade_strips(&mut chrome, metrics, right, ground, height);
    }
    if let Some((track, thumb)) = rects {
        let theme = theme_for(runtime, id);
        chrome.push(Primitive::SolidRect {
            rect: track,
            // A quiet groove on the page, whatever the muted surface is
            // (a yellow one in an ink-framed design).
            color: crate::widgets::theme::mix_color(theme.page, theme.separator, 0.35),
            corner_radius: theme.shape.pill(track.width),
        });
        chrome.push(Primitive::SolidRect {
            rect: thumb_paint(thumb),
            // Halfway from the track grey to the muted text, so the thumb meets 3:1
            // against its groove and not only against the page.
            color: crate::widgets::theme::mix_color(theme.track_color(), theme.text_muted, 0.5),
            corner_radius: theme.shape.pill(thumb.width - 2.0 * THUMB_PAINT_INSET),
        });
    }
    let desired = (!chrome.is_empty()).then_some(chrome);
    // The chrome is the viewport's ordinary paint. A wash laid under it and a
    // ring or border stroked after it are decorations, not ours to clear or
    // compare.
    let (end, washes) = scene.paint(id).map_or((0, [usize::MAX; 3]), |paint| {
        (
            ordinary_primitive_end(runtime, id, paint),
            decoration_washes(runtime, id),
        )
    });
    let changed = match scene.paint(id) {
        None => desired.is_some(),
        Some(paint) => {
            let mut current = paint.primitives[..end]
                .iter()
                .enumerate()
                .filter(|(at, _)| !washes.contains(at))
                .map(|(_, primitive)| primitive);
            match desired.as_ref() {
                Some(primitives) => !current.eq(primitives.iter()),
                None => current.next().is_some(),
            }
        }
    };
    if !changed {
        return true;
    }
    let paint = scene.paint_mut(id);
    if washes.iter().all(|&at| at == usize::MAX) {
        paint
            .primitives
            .splice(..end, desired.into_iter().flatten());
    } else {
        // The chrome first, then the washes in the order they went on, then
        // the strokes: where laying every decoration again puts them.
        let mut at = 0;
        paint.primitives.retain(|_| {
            at += 1;
            at > end || washes.contains(&(at - 1))
        });
        let chrome = desired.as_ref().map_or(0, |primitives| primitives.len());
        paint.primitives.splice(..0, desired.into_iter().flatten());
        runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            let rt = &mut *rt;
            for decoration in [&mut rt.ring, &mut rt.active, &mut rt.hover]
                .into_iter()
                .flatten()
            {
                if let Some((owner, position)) = decoration.background.as_mut() {
                    if *owner == id {
                        *position =
                            chrome + washes.iter().filter(|&&other| other < *position).count();
                    }
                }
            }
        });
    }
    scene.mark_dirty(id, DirtyFlags::PAINT);
    true
}

fn set_scroll_position(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    new: f32,
    notify: bool,
) -> bool {
    set_scroll_position_at(
        runtime,
        scene,
        id,
        new,
        notify,
        crate::widgets::now(runtime),
    )
}

pub(super) fn set_scroll_position_at(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    new: f32,
    notify: bool,
    now: Instant,
) -> bool {
    let current = scene.scroll_offset(id).y;
    if new == current {
        return false;
    }
    scene.set_scroll_offset(id, Point { x: 0.0, y: new });
    // Sub-pixel position changes can round to the already published semantic
    // value. Keep that no-op off the a11y dirty channel as well.
    if new.round() as i64 != current.round() as i64 {
        scene.set_a11y_value_i64(id, new.round() as i64);
    }
    emit_scrollbar_paint(runtime, scene, id);
    if notify {
        let callback = runtime.with(|rt| {
            rt.borrow_mut()
                .handlers
                .get_mut(id)
                .and_then(|handlers| handlers.scroll.take())
        });
        if let Some(mut callback) = callback {
            callback(new);
            runtime.with(|rt| {
                if let Some(handlers) = rt.borrow_mut().handlers.get_mut(id) {
                    handlers.scroll = Some(callback);
                }
            });
        }
        schedule_debounced_scroll(runtime, id, new, now);
    }
    true
}

fn schedule_debounced_scroll(runtime: &Runtime, id: WidgetId, offset: f32, now: Instant) {
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let Some(debounced) = rt
            .scrolls
            .get_mut(id)
            .and_then(|state| state.debounced.as_mut())
        else {
            return;
        };
        let burst_start = *debounced.burst_start.get_or_insert(now);
        let trailing = now.checked_add(debounced.delay).unwrap_or(now);
        let maximum = burst_start.checked_add(debounced.max_wait).unwrap_or(now);
        debounced.deadline = Some(trailing.min(maximum));
        debounced.latest_offset = offset;
    });
}

/// Returns the earliest pending trailing scroll callback. Native hosts combine
/// this with their other wake deadlines and use `ControlFlow::WaitUntil`.
pub fn next_scroll_callback_deadline(runtime: &Runtime) -> Option<Instant> {
    runtime.with(|rt| {
        rt.borrow()
            .scrolls
            .values()
            .filter_map(|state| {
                state
                    .debounced
                    .as_ref()
                    .and_then(|callback| callback.deadline)
            })
            .min()
    })
}

/// Runs every trailing scroll callback due at `now`, without retaining a runtime
/// borrow across application code. Returns whether any callback was fired.
///
/// A callback's schedule is cleared before invocation, beginning a fresh burst
/// for the next scroll mutation. Reinstallation is conditional on the viewport
/// still being retained, so purged scroll nodes cannot revive a pending callback.
pub fn fire_due_scroll_callbacks(runtime: &Runtime, now: Instant) -> bool {
    let ids: SmallVec<[WidgetId; 4]> = runtime.with(|rt| {
        rt.borrow()
            .scrolls
            .iter()
            .filter_map(|(id, state)| {
                state.debounced.as_ref().and_then(|callback| {
                    callback
                        .deadline
                        .is_some_and(|deadline| deadline <= now)
                        .then_some(id)
                })
            })
            .collect()
    });
    let mut fired = false;
    for id in ids {
        let callback = runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            let callback = rt
                .scrolls
                .get_mut(id)
                .and_then(|state| state.debounced.as_mut())?;
            if !callback.deadline.is_some_and(|deadline| deadline <= now) {
                return None;
            }
            callback.deadline = None;
            callback.burst_start = None;
            Some((callback.callback.take()?, callback.latest_offset))
        });
        let Some((mut callback, offset)) = callback else {
            continue;
        };
        callback(offset);
        runtime.with(|rt| {
            if let Some(callback_state) = rt
                .borrow_mut()
                .scrolls
                .get_mut(id)
                .and_then(|state| state.debounced.as_mut())
            {
                callback_state.callback = Some(callback);
            }
        });
        fired = true;
    }
    fired
}

/// Returns the stable remount identity configured for a scroll viewport.
pub fn scroll_restoration_key(runtime: &Runtime, id: WidgetId) -> Option<String> {
    runtime.with(|rt| {
        rt.borrow()
            .scrolls
            .get(id)
            .and_then(|state| state.restoration_key.as_deref())
            .map(str::to_owned)
    })
}

/// Whether this viewport draws and takes a native scrollbar.
pub fn scroll_has_scrollbar(runtime: &Runtime, id: WidgetId) -> bool {
    runtime.with(|rt| {
        rt.borrow()
            .scrolls
            .get(id)
            .is_some_and(|state| state.scrollbar)
    })
}

/// Whether this viewport requests conditional end-following across remounts.
pub fn scroll_follows_end(runtime: &Runtime, id: WidgetId) -> bool {
    runtime.with(|rt| {
        rt.borrow()
            .scrolls
            .get(id)
            .is_some_and(|state| state.follow_end)
    })
}

/// Whether the viewport currently rests at its final scroll position.
pub fn scroll_is_at_end(scene: &Scene, id: WidgetId) -> bool {
    scroll_metrics(scene, id).is_some_and(|metrics| metrics.max_offset - metrics.offset <= 1.0)
}

/// Clamps every retained scroll offset against freshly computed content geometry.
/// This is run after layout so an offset restored across a content remount remains
/// stable when possible and lands at the new end when the replacement is shorter.
pub fn clamp_scroll_offsets(runtime: &Runtime, scene: &mut Scene) -> bool {
    let ids: SmallVec<[WidgetId; 8]> = runtime.with(|rt| {
        rt.borrow()
            .scrolls
            .keys()
            .filter(|id| scene.node(*id).is_some())
            .collect()
    });
    let mut changed = false;
    for id in ids {
        if let Some(metrics) = scroll_metrics(scene, id) {
            changed |= set_scroll_position(runtime, scene, id, metrics.offset, false);
            emit_scrollbar_paint(runtime, scene, id);
        }
    }
    changed
}

/// One wheel-notch / scroll-action's worth of vertical scroll on a `Scroll` viewport
/// — the single inbound path shared by mouse-wheel input and an inbound AccessKit
/// `ScrollUp`/`ScrollDown` `ActionRequest` (SOUL §6.3). A **positive** `delta_y`
/// scrolls the content *up* (the offset grows toward the end); a negative one scrolls
/// back toward the start.
///
/// Acts only on a [`WidgetKind::Scroll`] node that has a laid-out viewport rect;
/// anything else returns `false`. The scrollable content height is the furthest bottom
/// edge of the node's *direct children* (their rects are absolute window-space)
/// measured from the viewport's top, and `max_offset = (content_height −
/// viewport_height).max(0)`. The new offset is `(current + delta_y).clamp(0,
/// max_offset)`; if the clamp leaves it unchanged (already at an end, or an empty
/// delta) nothing is touched and this returns `false`.
///
/// On a real move it writes the scene scroll-offset column
/// ([`Scene::set_scroll_offset`] — **paint-dirty only**, the renderer recomposites the
/// viewport's children, no relayout, SOUL §3.2) and updates the accessible value to
/// the rounded offset string. That value update is the one **budgeted** allocation on
/// this path (a fresh `String`, the `text_edit`-class cost of SOUL §4.1); everything
/// else here is alloc-free — the clamp is scalar math and the offset column mutates in
/// place. Finally it fires the widget's stored `on_scroll` handler with the new offset,
/// taken out of the registry *before* it runs so no registry borrow is held across
/// user code (§3.1, the same discipline as [`dispatch_click`]).
pub fn dispatch_scroll(runtime: &Runtime, scene: &mut Scene, id: WidgetId, delta_y: f32) -> bool {
    dispatch_scroll_at(runtime, scene, id, delta_y, crate::widgets::now(runtime))
}

/// Routes a wheel delta through the nested scroll chain under `point`.
///
/// The deepest viewport gets first refusal. When it is already at the requested
/// edge, the same delta bubbles to its nearest scroll ancestor, matching native
/// nested scroll behavior. A moved viewport consumes the wheel event.
pub fn dispatch_wheel_at(runtime: &Runtime, scene: &mut Scene, point: Point, delta_y: f32) -> bool {
    let mut target = hit_test_scroll_in(runtime, scene, point);
    while let Some(id) = target {
        if dispatch_scroll(runtime, scene, id, delta_y) {
            return true;
        }
        target = scroll_ancestor(scene, id);
    }
    false
}

fn scroll_ancestor(scene: &Scene, id: WidgetId) -> Option<WidgetId> {
    let mut parent = scene.node(id)?.parent;
    while let Some(candidate) = parent {
        let node = scene.node(candidate)?;
        if node.kind == WidgetKind::Scroll {
            return Some(candidate);
        }
        parent = node.parent;
    }
    None
}

pub(crate) fn dispatch_scroll_at(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    delta_y: f32,
    now: Instant,
) -> bool {
    let Some(metrics) = scroll_metrics(scene, id) else {
        return false;
    };
    interrupt_fling(runtime, id);
    let new = (metrics.offset + delta_y).clamp(0.0, metrics.max_offset);
    set_scroll_position_at(runtime, scene, id, new, true, now)
}

fn configured_scroll_at(
    runtime: &Runtime,
    scene: &Scene,
    point: Point,
    predicate: impl Fn(&ScrollState) -> bool,
) -> Option<WidgetId> {
    let mut candidate = hit_test_scroll_in(runtime, scene, point);
    while let Some(id) = candidate {
        let configured = runtime.with(|rt| rt.borrow().scrolls.get(id).is_some_and(&predicate));
        if configured {
            return Some(id);
        }
        candidate = scene
            .node(id)
            .and_then(|node| node.parent)
            .and_then(|mut id| loop {
                let node = scene.node(id)?;
                if node.kind == WidgetKind::Scroll {
                    return Some(id);
                }
                id = node.parent?;
            });
    }
    None
}

/// The scrollbar whose track is under `point`: its viewport, metrics and thumb.
fn scrollbar_at(
    runtime: &Runtime,
    scene: &Scene,
    point: Point,
) -> Option<(WidgetId, ScrollMetrics, Rect)> {
    let id = configured_scroll_at(runtime, scene, point, |state| state.scrollbar)?;
    let metrics = scroll_metrics(scene, id)?;
    let (track, thumb) = scrollbar_rects(metrics)?;
    track.contains(point).then_some((id, metrics, thumb))
}

/// Whether `point` is on a scrollbar thumb, which a press there captures.
pub(crate) fn scrollbar_thumb_at(runtime: &Runtime, scene: &Scene, point: Point) -> bool {
    scrollbar_at(runtime, scene, point).is_some_and(|(_, _, thumb)| thumb.contains(point))
}

/// Captures an optional native scrollbar thumb or pages its track. Returns `true`
/// whenever the press belongs to scrollbar chrome, even if the viewport was already
/// at the requested end, so content beneath the chrome never receives the click.
pub fn begin_scrollbar_pointer(runtime: &Runtime, scene: &mut Scene, point: Point) -> bool {
    let Some((id, metrics, thumb)) = scrollbar_at(runtime, scene, point) else {
        return false;
    };
    if thumb.contains(point) {
        runtime.with(|rt| {
            rt.borrow_mut().scrollbar_pointer = Some(ScrollbarPointerCapture {
                id,
                grab_offset: point.y - thumb.y,
            });
        });
    } else {
        let direction = if point.y < thumb.y { -1.0 } else { 1.0 };
        let page = (metrics.viewport.height - EDGE_AUTO_SCROLL_ZONE).max(1.0);
        let _ = dispatch_scroll(runtime, scene, id, direction * page);
    }
    true
}

/// Moves a captured scrollbar thumb, mapping track travel directly onto the full
/// content offset. Returns `true` only when the offset changed.
pub fn update_scrollbar_pointer(runtime: &Runtime, scene: &mut Scene, point: Point) -> bool {
    let Some(capture) = runtime.with(|rt| rt.borrow().scrollbar_pointer) else {
        return false;
    };
    let Some(metrics) = scroll_metrics(scene, capture.id) else {
        return false;
    };
    let Some((track, thumb)) = scrollbar_rects(metrics) else {
        return false;
    };
    let travel = track.height - thumb.height;
    if travel <= 0.0 {
        return false;
    }
    let thumb_y = (point.y - capture.grab_offset).clamp(track.y, track.bottom() - thumb.height);
    let offset = (thumb_y - track.y) / travel * metrics.max_offset;
    set_scroll_position(runtime, scene, capture.id, offset, true)
}

/// Releases any captured native scrollbar thumb.
pub fn end_scrollbar_pointer(runtime: &Runtime) -> bool {
    runtime.with(|rt| rt.borrow_mut().scrollbar_pointer.take().is_some())
}

/// The viewport whose scrollbar thumb is captured, if any.
pub(crate) fn scrollbar_pointer_target(runtime: &Runtime) -> Option<WidgetId> {
    runtime.with(|rt| rt.borrow().scrollbar_pointer.map(|capture| capture.id))
}

/// Hands a scrollbar thumb drag in progress on `previous` to `target`, its
/// viewport's counterpart in a rebuilt tree, so a remount under the held
/// button keeps the thumb following the pointer.
pub(crate) fn transfer_scrollbar_pointer(
    replacement: &Runtime,
    target: WidgetId,
    previous: &Runtime,
) {
    let Some(capture) = previous.with(|rt| rt.borrow().scrollbar_pointer) else {
        return;
    };
    replacement.with(|rt| {
        rt.borrow_mut().scrollbar_pointer = Some(ScrollbarPointerCapture {
            id: target,
            ..capture
        });
    });
}

/// Whether a scrollbar thumb currently owns the pointer stream.
pub fn scrollbar_pointer_active(runtime: &Runtime) -> bool {
    runtime.with(|rt| rt.borrow().scrollbar_pointer.is_some())
}

/// Updates edge-auto-scroll activation for a held pointer. Passing `held = false`
/// clears it immediately; custom hosts can call this from their pointer stream.
pub fn update_edge_auto_scroll(runtime: &Runtime, scene: &Scene, point: Point, held: bool) -> bool {
    let next = held
        .then(|| {
            configured_scroll_at(runtime, scene, point, |state| state.edge_auto_scroll).and_then(
                |id| {
                    let viewport = scene.layout(id)?.rect;
                    let direction = if point.y <= viewport.y + EDGE_AUTO_SCROLL_ZONE {
                        -1.0
                    } else if point.y >= viewport.bottom() - EDGE_AUTO_SCROLL_ZONE {
                        1.0
                    } else {
                        return None;
                    };
                    Some(EdgeAutoScrollState { id, direction })
                },
            )
        })
        .flatten();
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let changed = rt.edge_auto_scroll.map(|state| (state.id, state.direction))
            != next.map(|state| (state.id, state.direction));
        rt.edge_auto_scroll = next;
        changed
    })
}

/// Advances one active pointer-edge scroll step.
pub fn tick_edge_auto_scroll(runtime: &Runtime, scene: &mut Scene) -> bool {
    let Some(state) = runtime.with(|rt| rt.borrow().edge_auto_scroll) else {
        return false;
    };
    dispatch_scroll(
        runtime,
        scene,
        state.id,
        state.direction * EDGE_AUTO_SCROLL_STEP,
    )
}

/// Whether edge scrolling is active and can still move in its requested direction.
pub fn has_active_edge_auto_scroll(runtime: &Runtime, scene: &Scene) -> bool {
    let Some(state) = runtime.with(|rt| rt.borrow().edge_auto_scroll) else {
        return false;
    };
    scroll_metrics(scene, state.id).is_some_and(|metrics| {
        (state.direction < 0.0 && metrics.offset > 0.0)
            || (state.direction > 0.0 && metrics.offset < metrics.max_offset)
    })
}

/// A keyboard/AccessKit adjustment of a range widget's value (SOUL §6.3) — the
/// standard-browser slider keys: arrows step, PageUp/PageDown jump, Home/End pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adjust {
    /// Move by `n` steps; one step is 1% of the range (the browser
    /// `<input type=range>` default). Arrows pass ±1, PageUp/PageDown ±10.
    Steps(i32),
    /// Pin to the range minimum (Home).
    ToMin,
    /// Pin to the range maximum (End).
    ToMax,
}

/// One slider step as a fraction of the range — 1%, used when the builder does not
/// provide an explicit [`Slider::step`].
pub const SLIDER_STEP_FRACTION: f32 = 0.01;

pub fn format_slider_value(value: f32) -> String {
    let mut text = format!("{value:.4}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    if text == "-0" {
        text.clear();
        text.push('0');
    }
    text
}

pub fn quantize_slider(value: f32, min: f32, max: f32, step: f32) -> f32 {
    if max <= min {
        return min;
    }
    let clamped = value.clamp(min, max);
    if !step.is_finite() || step <= 0.0 {
        return clamped;
    }
    let snapped = min + ((clamped - min) / step).round() * step;
    snapped.clamp(min, max)
}

/// Sets a slider to an absolute value through the same retained mutation path used
/// by pointer scrubbing and AccessKit `SetValue`.
pub fn dispatch_set_slider_value(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    value: f32,
) -> bool {
    if !matches!(scene.node(id), Some(n) if n.kind == WidgetKind::Slider) {
        return false;
    }
    let disabled = scene
        .a11y(id)
        .map(|a| StateFlags(a.state).contains(StateFlags::DISABLED))
        .unwrap_or(false);
    if disabled || !value.is_finite() {
        return false;
    }
    let Some((old, min, max, step)) = runtime.with(|rt| {
        rt.borrow()
            .sliders
            .get(id)
            .map(|s| (s.value, s.min, s.max, s.step))
    }) else {
        return false;
    };
    let new = quantize_slider(value, min, max, step);
    if (new - old).abs() <= f32::EPSILON {
        return false;
    }
    runtime.with(|rt| {
        if let Some(s) = rt.borrow_mut().sliders.get_mut(id) {
            s.value = new;
        }
    });
    let frac = if max > min {
        ((new - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    emit_slider_paint(runtime, scene, id, frac, false);
    redecorate_after_refill(runtime, scene, id);
    scene.mark_dirty(id, DirtyFlags::PAINT);
    scene.set_a11y_value(id, Some(format_slider_value(new)));
    let cb = runtime.with(|rt| {
        rt.borrow_mut()
            .handlers
            .get_mut(id)
            .and_then(|h| h.change.take())
    });
    if let Some(mut cb) = cb {
        cb(new);
        runtime.with(|rt| {
            if let Some(h) = rt.borrow_mut().handlers.get_mut(id) {
                h.change = Some(cb);
            }
        });
    }
    true
}

/// Moves a slider to show `value` without firing its `on_change`: the program, not the
/// user, moved it (a playback position, say). Clamps and snaps like a user change, repaints
/// in place and keeps focus and the ring. Returns `true` if the value moved.
pub fn show_slider_value(runtime: &Runtime, scene: &mut Scene, id: WidgetId, value: f32) -> bool {
    if !matches!(scene.node(id), Some(n) if n.kind == WidgetKind::Slider) || !value.is_finite() {
        return false;
    }
    let Some((old, min, max, step)) = runtime.with(|rt| {
        rt.borrow()
            .sliders
            .get(id)
            .map(|s| (s.value, s.min, s.max, s.step))
    }) else {
        return false;
    };
    let new = quantize_slider(value, min, max, step);
    if (new - old).abs() <= f32::EPSILON {
        return false;
    }
    runtime.with(|rt| {
        if let Some(s) = rt.borrow_mut().sliders.get_mut(id) {
            s.value = new;
        }
    });
    let frac = if max > min {
        ((new - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let disabled = scene
        .a11y(id)
        .map(|a| StateFlags(a.state).contains(StateFlags::DISABLED))
        .unwrap_or(false);
    emit_slider_paint(runtime, scene, id, frac, disabled);
    redecorate_after_refill(runtime, scene, id);
    scene.mark_dirty(id, DirtyFlags::PAINT);
    scene.set_a11y_value(id, Some(format_slider_value(new)));
    true
}

/// Scrubs a slider from a logical pointer position. Positions outside the rail
/// clamp to the nearest endpoint, matching native range controls.
pub fn dispatch_slider_pointer(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    point: Point,
) -> bool {
    if !matches!(scene.node(id), Some(n) if n.kind == WidgetKind::Slider) {
        return false;
    }
    let Some(rect) = scene.layout(id).map(|layout| layout.rect) else {
        return false;
    };
    let Some((min, max)) = runtime.with(|rt| rt.borrow().sliders.get(id).map(|s| (s.min, s.max)))
    else {
        return false;
    };
    if rect.width <= 0.0 || max <= min {
        return false;
    }
    let fraction = ((point.x - rect.x) / rect.width).clamp(0.0, 1.0);
    dispatch_set_slider_value(runtime, scene, id, min + (max - min) * fraction)
}

/// Adjusts a slider's value — the single inbound path shared by the keyboard
/// (arrows / PageUp / PageDown / Home / End on the focused slider) and an inbound
/// AccessKit `Increment`/`Decrement` `ActionRequest` (SOUL §6.3). Clamps to the
/// slider's `[min, max]`, re-emits the track + fill paint in place, updates the
/// accessible value, and fires the stored `on_change` handler with the new value
/// (taken out of the registry before it runs — §3.1). Returns `true` if the value
/// actually moved; a slider already at the targeted end is a no-op. A disabled or
/// non-slider target returns `false`.
pub fn dispatch_adjust(runtime: &Runtime, scene: &mut Scene, id: WidgetId, adjust: Adjust) -> bool {
    // A splitter steps its line the same way.
    if let Some(moved) = adjust_splitter(runtime, scene, id, adjust) {
        return moved;
    }
    if !matches!(scene.node(id), Some(n) if n.kind == WidgetKind::Slider) {
        return false;
    }
    let disabled = scene
        .a11y(id)
        .map(|a| StateFlags(a.state).contains(StateFlags::DISABLED))
        .unwrap_or(false);
    if disabled {
        return false;
    }
    let Some((value, min, max, step)) = runtime.with(|rt| {
        rt.borrow()
            .sliders
            .get(id)
            .map(|s| (s.value, s.min, s.max, s.step))
    }) else {
        return false;
    };
    let target = match adjust {
        Adjust::Steps(n) => value + step * n as f32,
        Adjust::ToMin => min,
        Adjust::ToMax => max,
    };
    dispatch_set_slider_value(runtime, scene, id, target)
}

/// A keyboard activation key, resolved by the caller (SOUL §6.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivateKey {
    Enter,
    Space,
}

/// Activates a widget from the keyboard with the standard browser matrix
/// (SOUL §6.3): a button takes Enter *and* Space; a link takes Enter only; a
/// checkbox / switch / radio takes Space only; tabs, list items, dropdowns and
/// selectable table rows take both. Returns `None` when `key` does not activate
/// this widget kind (the caller falls through to page scrolling — a Space on a
/// focused link scrolls, exactly like a browser), and `Some(changed)` when the
/// key was consumed — `changed` is [`dispatch_click`]'s result, so a consumed
/// activation with no handler is still consumed (`Some(false)`).
pub fn dispatch_key_activate(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    key: ActivateKey,
) -> Option<bool> {
    let kind = scene.node(id)?.kind;
    let activates = match kind {
        WidgetKind::Button => true,
        WidgetKind::Link => key == ActivateKey::Enter,
        WidgetKind::Checkbox | WidgetKind::Radio => key == ActivateKey::Space,
        // A switch acts at once, as a button does, so Enter flips it too,
        // as in native toolkits.
        WidgetKind::Switch => true,
        WidgetKind::Tab
        | WidgetKind::ListItem
        | WidgetKind::Dropdown
        | WidgetKind::DropdownOption
        | WidgetKind::TableRow => true,
        _ => false,
    };
    if !activates {
        return None;
    }
    Some(dispatch_click(runtime, scene, id))
}

/// The nearest [`WidgetKind::Scroll`] ancestor of `from` (SOUL §6.3) — the
/// viewport a keyboard scroll targets when focus sits inside one, exactly like a
/// browser scrolling the container around the focused element.
pub fn enclosing_scroll(scene: &Scene, from: WidgetId) -> Option<WidgetId> {
    let mut cur = scene.node(from)?.parent;
    while let Some(id) = cur {
        let node = scene.node(id)?;
        if node.kind == WidgetKind::Scroll {
            return Some(id);
        }
        cur = node.parent;
    }
    None
}

/// Scrolls every [`WidgetKind::Scroll`] around `from` the least distance that
/// shows `rect` (window-space layout coordinates, scroll offsets not applied),
/// innermost viewport first, as a browser's `scrollIntoView({block: "nearest"})`
/// does. A rect taller than a viewport keeps its top edge in view. Returns
/// `true` if any viewport moved.
///
/// Each move goes through [`dispatch_scroll`], so `on_scroll`, the scrollbar and
/// the accessible value follow. Only a real move allocates (that value string);
/// a target already in view costs a walk up the parents and some float math.
pub fn reveal_rect(runtime: &Runtime, scene: &mut Scene, from: WidgetId, rect: Rect) -> bool {
    let (mut top, mut bottom) = (rect.y, rect.bottom());
    let mut moved = false;
    let mut cur = enclosing_scroll(scene, from);
    while let Some(viewport) = cur {
        if let Some(metrics) = scroll_metrics(scene, viewport) {
            let visible_top = metrics.viewport.y + metrics.offset;
            let visible_bottom = visible_top + metrics.viewport.height;
            let delta = if top < visible_top {
                top - visible_top
            } else if bottom > visible_bottom {
                (bottom - visible_bottom).min(top - visible_top)
            } else {
                0.0
            };
            if delta != 0.0 {
                moved |= dispatch_scroll(runtime, scene, viewport, delta);
            }
            // What the next viewport out sees is this rect where this viewport
            // now shows it (its content moved up by the whole offset, not just
            // by this move), cut to the part this viewport lets through.
            let shown_at = scene
                .scroll_offset(viewport)
                .y
                .clamp(0.0, metrics.max_offset);
            top = (top - shown_at).clamp(metrics.viewport.y, metrics.viewport.bottom());
            bottom = (bottom - shown_at).clamp(metrics.viewport.y, metrics.viewport.bottom());
        }
        cur = enclosing_scroll(scene, viewport);
    }
    moved
}

/// Room a keyboard reveal keeps between a focused control's ring and the edge of
/// the viewport it scrolls into: about one row, so the row after it shows too and
/// the ring never sits in an edge fade.
pub const FOCUS_REVEAL_AIR: f32 = 40.0;

/// What a reveal of the control `id` aims at: its laid-out box with the
/// keyboard focus ring around it, or for the focused text area the caret row
/// plus the area's padding, so typing and arrows keep the caret in view rather
/// than the whole (possibly very tall) area. `None` while it has no layout.
pub fn reveal_target(
    runtime: &Runtime,
    scene: &Scene,
    shaper: &mut TextShaper,
    id: WidgetId,
) -> Option<Rect> {
    let rect = scene.layout(id).map(|b| b.rect).filter(|r| !r.is_empty())?;
    let focused = scene
        .a11y(id)
        .is_some_and(|a| StateFlags(a.state).contains(StateFlags::FOCUSED));
    if !focused {
        return Some(with_open_list(scene, id, rect));
    }
    if scene
        .node(id)
        .is_some_and(|n| n.kind == WidgetKind::TextArea)
    {
        return Some(
            crate::widgets::text_area::caret_rect(runtime, shaper, id, rect).unwrap_or(rect),
        );
    }
    // Past the ring, a little air: a ring that stops on the viewport's edge reads
    // as cut off by whatever borders the viewport.
    // The air shrinks in a viewport too short for it on both sides, so the control itself
    // still comes fully into view.
    let ring = focus_ring_reach(scene, id);
    let air = enclosing_scroll(scene, id)
        .and_then(|viewport| scroll_metrics(scene, viewport))
        .map_or(FOCUS_REVEAL_AIR, |metrics| {
            FOCUS_REVEAL_AIR.min(((metrics.viewport.height - rect.height) / 2.0 - ring).max(0.0))
        });
    let reach = ring + air;
    let ringed = Rect::new(
        rect.x - reach,
        rect.y - reach,
        rect.width + 2.0 * reach,
        rect.height + 2.0 * reach,
    );
    Some(with_open_list(scene, id, ringed))
}

/// `rect` grown to take in the open list of the dropdown or combo box whose
/// trigger is `id`, so a reveal of an open dropdown shows its options too.
/// A dropdown opens by a remount that keeps focus on its trigger; revealing
/// only the trigger left a list that opens below a scroll viewport's edge
/// cut off by it. `rect` alone for any other control.
fn with_open_list(scene: &Scene, id: WidgetId, rect: Rect) -> Rect {
    let expanded = scene.a11y(id).is_some_and(|a| {
        Role::from_u16(a.role) == Role::ComboBox
            && StateFlags(a.state).contains(StateFlags::EXPANDED)
    });
    if !expanded {
        return rect;
    }
    let Some(wrapper) = scene.node(id).and_then(|node| node.parent) else {
        return rect;
    };
    let list = scene.node(wrapper).and_then(|node| {
        node.children.iter().copied().find(|&child| {
            scene.is_overlay(child)
                && scene.overlay_level(child) == crate::widgets::POPUP_OVERLAY_LEVEL
        })
    });
    match list.and_then(|list| scene.layout(list)).map(|b| b.rect) {
        Some(list) if !list.is_empty() => rect.union(&list),
        _ => rect,
    }
}

/// [`reveal_rect`] for the [`reveal_target`] of the control `id`.
pub fn reveal_widget(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    id: WidgetId,
) -> bool {
    // A control already in full view, ring and all, stays where it is: Tab onto it does not
    // move the page for the sake of the air around it.
    if ringed_rect(scene, id)
        .is_some_and(|bare| rect_in_view(scene, id, with_open_list(scene, id, bare)))
    {
        return false;
    }
    match reveal_target(runtime, scene, shaper, id) {
        Some(rect) => reveal_rect(runtime, scene, id, rect),
        None => false,
    }
}

/// The laid-out box of `id` with its focus ring around it, for a focused control that is not
/// a text area (a text area reveals its caret). `None` otherwise.
fn ringed_rect(scene: &Scene, id: WidgetId) -> Option<Rect> {
    let rect = scene.layout(id).map(|b| b.rect).filter(|r| !r.is_empty())?;
    let focused = scene
        .a11y(id)
        .is_some_and(|a| StateFlags(a.state).contains(StateFlags::FOCUSED));
    let text_area = scene
        .node(id)
        .is_some_and(|n| n.kind == WidgetKind::TextArea);
    if !focused || text_area {
        return None;
    }
    let reach = focus_ring_reach(scene, id);
    Some(Rect::new(
        rect.x - reach,
        rect.y - reach,
        rect.width + 2.0 * reach,
        rect.height + 2.0 * reach,
    ))
}

/// Whether `rect` (window-space layout coordinates, scroll offsets not applied) shows in full
/// through every [`WidgetKind::Scroll`] around `from`.
fn rect_in_view(scene: &Scene, from: WidgetId, rect: Rect) -> bool {
    let (mut top, mut bottom) = (rect.y, rect.bottom());
    let mut cur = enclosing_scroll(scene, from);
    while let Some(viewport) = cur {
        if let Some(metrics) = scroll_metrics(scene, viewport) {
            let visible_top = metrics.viewport.y + metrics.offset;
            let visible_bottom = visible_top + metrics.viewport.height;
            if top < visible_top - 0.5 || bottom > visible_bottom + 0.5 {
                return false;
            }
            let shown_at = scene
                .scroll_offset(viewport)
                .y
                .clamp(0.0, metrics.max_offset);
            top -= shown_at;
            bottom -= shown_at;
        }
        cur = enclosing_scroll(scene, viewport);
    }
    true
}

/// Asks for `id` to be revealed once layout has settled: a layout that is still
/// pending would put its rect in the wrong place. [`flush_pending_reveal`] runs
/// it after the layout pass.
pub fn request_reveal(runtime: &Runtime, id: WidgetId) {
    runtime.with(|rt| rt.borrow_mut().pending_reveal = Some(id));
}

/// The widget a [`request_reveal`] is waiting to show, if any. A remount
/// carries it to the replacement tree.
pub fn pending_reveal(runtime: &Runtime) -> Option<WidgetId> {
    runtime.with(|rt| rt.borrow().pending_reveal)
}

/// Runs the reveal [`request_reveal`] queued, if its widget is still mounted.
pub fn flush_pending_reveal(runtime: &Runtime, scene: &mut Scene, shaper: &mut TextShaper) -> bool {
    let Some(id) = runtime.with(|rt| rt.borrow_mut().pending_reveal.take()) else {
        return false;
    };
    scene.node(id).is_some() && reveal_widget(runtime, scene, shaper, id)
}

/// The first [`WidgetKind::Scroll`] viewport in tree pre-order (SOUL §6.3) — the
/// "document" a keyboard scroll falls back to when nothing focused sits inside
/// one, the way PageDown scrolls a browser page with no focus.
pub fn first_scroll(scene: &Scene) -> Option<WidgetId> {
    first_scroll_in(scene, scene.root()?)
}

/// The first scroll viewport in `root`'s subtree. Dialog keyboard routing uses
/// this to keep page keys inside an active modal.
pub fn first_scroll_in(scene: &Scene, root: WidgetId) -> Option<WidgetId> {
    fn rec(scene: &Scene, id: WidgetId) -> Option<WidgetId> {
        let node = scene.node(id)?;
        if node.kind == WidgetKind::Scroll {
            return Some(id);
        }
        for &c in &node.children {
            if let Some(found) = rec(scene, c) {
                return Some(found);
            }
        }
        None
    }
    rec(scene, root)
}

// ---------------------------------------------------------------------------
// the keyboard focus ring (SOUL §6.3 — focus must be *visible* to be usable)
// ---------------------------------------------------------------------------
