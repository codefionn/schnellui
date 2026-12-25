//! What must hold of touch: a tap is a click, a scroll follows the finger, and
//! a finger that is gone leaves nothing behind.

use proptest::prelude::*;
use schnellui::scene::{Point, WidgetId};
use schnellui::widgets::scroll_metrics;

use crate::clicks::{clamped, ms, prepared, same, MultiClick};
use crate::components::{Component, Mount};
use crate::ops::{aim_point, apply, finish_animations, Op};
use crate::oracle::{diff, guarded, semantics_diff, snapshot};
use crate::scrolling::viewports;
use crate::{HeadlessHost, PointerButton, TouchPhase};

/// How far a finger moves before the window host takes it for a scroll or a
/// drag, in logical px. Mirrors `SLOP` in `windowed/touch.rs`.
const SLOP: f32 = 8.0;

/// With every finger up the gesture is over, and with the buttons up too the
/// window holds no press and no drag.
pub fn settled(host: &HeadlessHost) -> Result<(), String> {
    let (gesture, fingers) = host.touch_state();
    if fingers > 0 {
        return Ok(());
    }
    if gesture != "idle" {
        return Err(format!("no finger is down, but the gesture is {gesture}"));
    }
    if host.held() {
        return Ok(());
    }
    let held = host.pointer_state();
    if held.contains("true") || !held.contains("\"raw_captured\":0") {
        return Err(format!("nothing is pressed, but the window holds {held}"));
    }
    if host.app().content_drag_pending() {
        return Err("nothing is pressed, but a drag is under way".into());
    }
    Ok(())
}

/// Like [`prepared`], with every fling and animation over and the pointer gone.
fn at_rest(component: &Component, mount: Mount, before: &[Op]) -> HeadlessHost {
    let mut host = prepared(component, mount, before);
    for finger in 0..3 {
        host.touch(TouchPhase::Cancel, finger, Point { x: 0.0, y: 0.0 });
    }
    host.window_focus(true);
    host.pointer_leave();
    finish_animations(&mut host);
    host
}

/// One to three taps end as the same clicks of a mouse that then leaves do:
/// the same activations, carets, selections, menus and paint.
pub fn tap_is_a_click(
    component: &Component,
    mount: Mount,
    before: &[Op],
    taps: &MultiClick,
    count: u8,
) -> Result<(), String> {
    guarded(|| {
        let mut finger = at_rest(component, mount, before);
        let mut mouse = at_rest(component, mount, before);
        let Some(mut p) = aim_point(finger.app(), taps.n, taps.corner) else {
            return Ok(());
        };
        let mut points = Vec::new();
        for i in 0..usize::from(count) {
            // Short of a long press.
            let hold = taps.hold[i].min(480);
            finger.touch(TouchPhase::Down, 0, p);
            finger.advance(ms(hold));
            finger.touch(TouchPhase::Up, 0, p);
            settled(&finger)?;

            mouse.advance(ms(hold));
            mouse.pointer_move(p);
            mouse.press(PointerButton::Left);
            mouse.release(PointerButton::Left);
            mouse.pointer_leave();

            points.push(p);
            if i + 1 < usize::from(count) {
                finger.advance(ms(taps.pause[i]));
                mouse.advance(ms(taps.pause[i]));
                let (dx, dy) = taps.drift[i];
                p = clamped(
                    &finger,
                    Point {
                        x: p.x + dx,
                        y: p.y + dy,
                    },
                );
            }
        }
        same(&mut finger, "tapped", &mut mouse, "clicked")
            .map_err(|e| format!("at {points:?}: {e}"))
    })
}

/// A finger that goes down, wobbles and is taken away again changes nothing.
pub fn cancelled(
    component: &Component,
    mount: Mount,
    before: &[Op],
    n: u8,
    corner: bool,
    hold: u32,
    wobble: (f32, f32),
) -> Result<(), String> {
    guarded(|| {
        let mut touched = at_rest(component, mount, before);
        let mut left_alone = at_rest(component, mount, before);
        let Some(p) = aim_point(touched.app(), n, corner) else {
            return Ok(());
        };
        touched.touch(TouchPhase::Down, 0, p);
        touched.advance(ms(hold));
        left_alone.advance(ms(hold));
        touched.touch(
            TouchPhase::Move,
            0,
            Point {
                x: p.x + wobble.0,
                y: p.y + wobble.1,
            },
        );
        touched.touch(TouchPhase::Cancel, 0, p);
        settled(&touched)?;
        same(&mut touched, "touched", &mut left_alone, "left alone")
            .map_err(|e| format!("at {p:?}: {e}"))
    })
}

fn offsets(host: &HeadlessHost) -> Vec<(WidgetId, f32, f32)> {
    let scene = host.app().scene();
    viewports(host.app())
        .into_iter()
        .filter_map(|id| {
            Some((
                id,
                scene.scroll_offset(id).y,
                scroll_metrics(scene, id)?.max_offset,
            ))
        })
        .collect()
}

/// While a finger scrolls, one viewport follows it, pixel for pixel past the
/// slop and never past its ends, and no other moves.
pub fn follows(
    component: &Component,
    mount: Mount,
    before: &[Op],
    from: (f32, f32),
    moves: &[f32],
) -> Result<(), String> {
    guarded(|| {
        let mut host = at_rest(component, mount, before);
        let size = host.app().size();
        let x = size.width * from.0;
        let mut y = size.height * from.1;
        let start = offsets(&host);
        host.touch(TouchPhase::Down, 0, Point { x, y });
        let mut before = start.clone();
        let mut moved: Option<WidgetId> = None;
        let mut travelled = 0.0f32;
        for (i, dy) in moves.iter().enumerate() {
            let was_past = host.touch_state().0 == "pan";
            y += dy;
            travelled += dy;
            host.touch(TouchPhase::Move, 0, Point { x, y });
            let now = offsets(&host);
            if now.len() != before.len() {
                return Ok(());
            }
            let panning = host.touch_state().0 == "pan";
            let step = if was_past {
                *dy
            } else {
                travelled - SLOP * travelled.signum()
            };
            for (old, new) in before.iter().zip(&now) {
                if old.0 != new.0 || (old.2 - new.2).abs() > 0.01 {
                    // The content changed under the finger.
                    return Ok(());
                }
                if (old.1 - new.1).abs() < 0.01 {
                    // At rest, and rightly so unless it was the one held.
                    let stuck = (old.1 - step).clamp(0.0, old.2);
                    if panning && moved == Some(old.0) && (stuck - old.1).abs() > 0.02 {
                        return Err(format!(
                            "move {i} by {step} left {:?} at {} (it reaches {})",
                            old.0, old.1, old.2
                        ));
                    }
                    continue;
                }
                if !panning {
                    // A drag may scroll at an edge; that is not this rule.
                    return Ok(());
                }
                if moved.is_some_and(|id| id != old.0) {
                    return Err(format!("move {i} scrolled {:?}, not {moved:?}", old.0));
                }
                moved = Some(old.0);
                let expected = (old.1 - step).clamp(0.0, old.2);
                if (new.1 - expected).abs() > 0.05 {
                    return Err(format!(
                        "move {i} by {step} took {:?} from {} to {}, not {expected}",
                        old.0, old.1, new.1
                    ));
                }
            }
            before = now;
        }
        // Resting first, it does not fling.
        host.advance(ms(100));
        let rested = offsets(&host);
        let scrolled = host.touch_state().0 == "pan";
        host.touch(TouchPhase::Up, 0, Point { x, y });
        finish_animations(&mut host);
        if scrolled && offsets(&host) != rested {
            return Err(format!(
                "the content moved after the lift: {rested:?} to {:?}",
                offsets(&host)
            ));
        }
        settled(&host)
    })
}

/// The same flick drawn at two frame rates ends at the same place, inside three
/// seconds, and paints the same there.
pub fn fling_ignores_frames(
    component: &Component,
    mount: Mount,
    before: &[Op],
    swipe: &Op,
    frames: &[u32],
) -> Result<(), String> {
    guarded(|| {
        let mut steady = at_rest(component, mount, before);
        let mut uneven = at_rest(component, mount, before);
        apply(&mut steady, swipe, mount.size, false);
        apply(&mut uneven, swipe, mount.size, false);
        let total = 4000;
        for _ in 0..total / 16 {
            steady.advance(ms(16));
        }
        let mut spent = 0;
        for frame in frames.iter().cycle() {
            if spent + frame >= total {
                break;
            }
            uneven.advance(ms(*frame));
            spent += frame;
        }
        uneven.advance(ms(total - spent));
        if steady.animating() {
            return Err("a fling runs for more than four seconds".into());
        }
        for (a, b) in offsets(&steady).iter().zip(offsets(&uneven)) {
            if (a.1 - b.1).abs() > 0.05 {
                return Err(format!(
                    "the fling ended at {} at 60 frames per second and at {} at {frames:?} ms",
                    a.1, b.1
                ));
            }
        }
        same(&mut steady, "steady", &mut uneven, "uneven")
    })
}

/// X11 moves the mouse pointer along with the first finger and reports that as
/// well. Whatever the fingers do, the app must not see it.
pub fn mouse_echo(component: &Component, mount: Mount, ops: &[Op]) -> Result<(), String> {
    guarded(|| {
        let mut plain = (component.mount)(&mount);
        let mut echoed = (component.mount)(&mount);
        for (step, op) in ops.iter().enumerate() {
            let Some(op) = crate::ops::pinned(plain.app(), op) else {
                continue;
            };
            if let Op::Touch { phase, x, y, .. } = op {
                let size = echoed.app().size();
                // Only a finger that is down, or goes down, has an echo.
                if phase == TouchPhase::Down || echoed.touch_state().1 > 0 {
                    echoed.pointer_move(Point {
                        x: size.width * x,
                        y: size.height * y,
                    });
                }
            }
            apply(&mut plain, &op, mount.size, false);
            apply(&mut echoed, &op, mount.size, false);
            let at = || format!("after step {step} {op:?}");
            let (a, b) = (plain.touch_state(), echoed.touch_state());
            if a != b {
                return Err(format!("{}: alone {a:?}, echoed {b:?}", at()));
            }
            if let Some(d) = semantics_diff("alone", plain.app(), "echoed", echoed.app()) {
                return Err(format!("{}: {d}", at()));
            }
            if let Some(d) = diff(
                "alone",
                &snapshot(plain.app()),
                "echoed",
                &snapshot(echoed.app()),
            ) {
                return Err(format!("{}: {d}", at()));
            }
        }
        Ok(())
    })
}

/// Finger events with waits between them, and nothing else.
pub fn fingers_only() -> impl Strategy<Value = Op> {
    prop_oneof![
        5 => crate::ops::finger(),
        1 => prop_oneof![1u32..100, 100u32..700].prop_map(Op::Wait),
    ]
}
