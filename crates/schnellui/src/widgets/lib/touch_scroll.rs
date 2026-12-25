//! Scrolling by touch: the viewport a finger holds, and the fling that carries
//! on after a flick.
//!
//! One viewport is latched when the pan starts and keeps the gesture until the
//! finger lifts. The state lives in the widget runtime, next to the scrollbar
//! capture, so it follows its viewport through remounts and goes with it when
//! its branch is removed.

use super::*;

/// How fast a fling dies out: after this long it has 1/e of its speed left.
const FLING_TIME: f32 = 0.325;
/// Slower than this at the lift, in logical px per second, the content stays
/// where the finger left it.
const FLING_MIN_SPEED: f32 = 50.0;
/// Faster than this counts as this fast.
const FLING_MAX_SPEED: f32 = 8000.0;
/// A fling with less than this left to go jumps there and ends.
const FLING_REST: f32 = 0.5;

/// The viewport a touch scrolls.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TouchScroll {
    pub(crate) id: WidgetId,
    /// `None` while the finger still holds the content.
    fling: Option<Fling>,
}

/// Exponential decay from the lift on. The way covered at a time is computed
/// from the lift, not from the frame before, so where a fling ends does not
/// depend on how many frames it took.
#[derive(Clone, Copy, Debug)]
struct Fling {
    start: Instant,
    /// The whole way it would go, in offset pixels.
    travel: f32,
    /// The part already applied.
    done: f32,
}

/// The viewport a pan at `point` moves: the deepest one that can move by
/// `delta`, else the deepest whose content overflows at all. With `within`,
/// only viewports inside that subtree count.
pub(crate) fn touch_scroll_target(
    runtime: &Runtime,
    scene: &Scene,
    point: Point,
    delta: f32,
    within: Option<WidgetId>,
) -> Option<WidgetId> {
    let mut overflowing = None;
    let mut candidate = hit_test_scroll_in(runtime, scene, point);
    while let Some(id) = candidate {
        if within.is_some_and(|root| !is_in_subtree(scene, id, root)) {
            break;
        }
        if let Some(metrics) = scroll_metrics(scene, id).filter(|m| m.max_offset > 0.0) {
            let moves = (delta > 0.0 && metrics.offset < metrics.max_offset)
                || (delta < 0.0 && metrics.offset > 0.0);
            if moves {
                return Some(id);
            }
            overflowing = overflowing.or(Some(id));
        }
        candidate = enclosing_scroll(scene, id);
    }
    overflowing
}

/// Gives the viewport `id` to the finger.
pub(crate) fn hold_touch_scroll(runtime: &Runtime, id: WidgetId) {
    runtime.with(|rt| rt.borrow_mut().touch_scroll = Some(TouchScroll { id, fling: None }));
}

/// The viewport a finger holds or a fling moves, if any.
pub(crate) fn touch_scroll(runtime: &Runtime) -> Option<TouchScroll> {
    runtime.with(|rt| rt.borrow().touch_scroll)
}

/// Whether a finger holds a viewport.
pub(crate) fn touch_scroll_held(runtime: &Runtime) -> bool {
    touch_scroll(runtime).is_some_and(|touch| touch.fling.is_none())
}

/// Whether a fling is moving a viewport.
pub fn touch_fling_active(runtime: &Runtime) -> bool {
    touch_scroll(runtime).is_some_and(|touch| touch.fling.is_some())
}

/// Lets go of the viewport and stops a fling where it is. Returns whether one
/// was running.
pub(crate) fn stop_touch_scroll(runtime: &Runtime) -> bool {
    runtime
        .with(|rt| rt.borrow_mut().touch_scroll.take())
        .is_some_and(|touch| touch.fling.is_some())
}

/// Ends a fling of `id`: something else scrolls it now.
pub(super) fn interrupt_fling(runtime: &Runtime, id: WidgetId) {
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        if rt
            .touch_scroll
            .is_some_and(|touch| touch.id == id && touch.fling.is_some())
        {
            rt.touch_scroll = None;
        }
    });
}

/// The finger that held the viewport lifted while the offset changed by
/// `velocity` logical px per second.
pub(crate) fn fling_touch_scroll(runtime: &Runtime, velocity: f32) {
    let start = crate::widgets::now(runtime);
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let Some(mut touch) = rt.touch_scroll.take() else {
            return;
        };
        if !velocity.is_finite() || velocity.abs() < FLING_MIN_SPEED {
            return;
        }
        touch.fling = Some(Fling {
            start,
            travel: velocity.clamp(-FLING_MAX_SPEED, FLING_MAX_SPEED) * FLING_TIME,
            done: 0.0,
        });
        rt.touch_scroll = Some(touch);
    });
}

/// Moves a running fling to where it is now. Returns whether anything moved.
pub(crate) fn tick_touch_fling(runtime: &Runtime, scene: &mut Scene) -> bool {
    let Some(TouchScroll {
        id,
        fling: Some(fling),
    }) = touch_scroll(runtime)
    else {
        return false;
    };
    let now = crate::widgets::now(runtime);
    let elapsed = now.saturating_duration_since(fling.start).as_secs_f32();
    let mut done = fling.travel * (1.0 - (-elapsed / FLING_TIME).exp());
    let mut over = (fling.travel - done).abs() < FLING_REST;
    if over {
        done = fling.travel;
    }
    let step = done - fling.done;
    let mut moved = false;
    match scroll_metrics(scene, id) {
        Some(metrics) => {
            let new = (metrics.offset + step).clamp(0.0, metrics.max_offset);
            // Against an end there is nothing left to do.
            over |= (step > 0.0 && new >= metrics.max_offset) || (step < 0.0 && new <= 0.0);
            // Written before the scroll handler runs, which may scroll itself.
            runtime.with(|rt| {
                rt.borrow_mut().touch_scroll = (!over).then_some(TouchScroll {
                    id,
                    fling: Some(Fling { done, ..fling }),
                });
            });
            moved = set_scroll_position_at(runtime, scene, id, new, true, now);
        }
        None => {
            let _ = stop_touch_scroll(runtime);
        }
    }
    moved
}

/// Hands a pan or fling on `previous` to `target`, its viewport's counterpart
/// in a rebuilt tree.
pub(crate) fn transfer_touch_scroll(replacement: &Runtime, target: WidgetId, touch: TouchScroll) {
    replacement.with(|rt| {
        rt.borrow_mut().touch_scroll = Some(TouchScroll {
            id: target,
            ..touch
        });
    });
}
