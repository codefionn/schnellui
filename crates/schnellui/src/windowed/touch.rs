//! Touch input.
//!
//! A finger can mean a click, a scroll or a drag, and which one shows only
//! once it moves, rests or lifts. This module decides, then plays the gesture
//! through the handlers a mouse uses, so a widget needs no touch code of its
//! own: a tap is a press and a release, a drag is a held left button and a long
//! press is a right click. Scrolling alone has a path of its own, since the
//! content follows the finger and flings on when it lifts
//! (`widgets/lib/touch_scroll.rs`).
//!
//! The first finger leads. More fingers only ever scroll: a second one before
//! the gesture is known rules out the tap and the long press, and during a
//! scroll the content goes on with the finger that stays.
//!
//! No finger hovers, so the pointer leaves the window when the gesture ends.

use smallvec::SmallVec;
use winit::event::{DeviceId, TouchPhase};

use super::event_handler::EventTail;
use super::*;
use schnellui::widgets::TouchDrag;

/// How far a finger may wander, in logical px, and still tap.
const SLOP: f32 = 8.0;
/// How long a finger rests before the control under it shows as pressed. A
/// scroll is under way by then, so its start does not flash the controls.
const FEEDBACK_DELAY: Duration = Duration::from_millis(80);
/// How long a finger rests before it is a long press.
const LONG_PRESS: Duration = Duration::from_millis(500);
/// How far apart the taps of a double tap may land. A finger aims worse than a
/// mouse (`MULTI_CLICK_SLOP`).
pub(super) const MULTI_TAP_SLOP: f32 = 24.0;
/// The part of a scroll whose speed the fling takes over.
const VELOCITY_WINDOW: Duration = Duration::from_millis(100);
/// A finger that rested this long before it lifted flings nothing.
const VELOCITY_REST: Duration = Duration::from_millis(50);
/// Moves this close together are one velocity sample. Without it a fast
/// digitizer would fill the ring in less than the window.
const SAMPLE_GAP: Duration = Duration::from_millis(6);
const SAMPLES: usize = 20;

/// winit numbers fingers per device. Input from the debug server and the tests
/// has no device.
pub(super) type FingerId = (Option<DeviceId>, u64);

#[derive(Clone, Copy, Debug)]
struct Finger {
    id: FingerId,
    start: PhysicalPosition<f64>,
    at: PhysicalPosition<f64>,
}

/// What the fingers on the window are doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Gesture {
    #[default]
    Idle,
    /// Down and not moved far: a tap, unless it moves or rests.
    Pending { since: Instant },
    /// Down where a tap would mean nothing any more, because it caught a
    /// fling or a second finger came. It can still scroll.
    ScrollOnly,
    /// The lead finger holds a viewport (`widgets::TouchScroll`).
    Pan,
    /// The lead finger scrolls a raw surface, such as a terminal.
    Surface,
    /// The lead finger holds the left button.
    Drag,
    /// The same, after a long press that selected the word under it.
    SelectWord,
    /// A long press on something draggable. Moving on drags it; lifting
    /// leaves the menu, if one opened.
    PickUp,
    /// A long press that did its work, or shows a tooltip until it lifts.
    Held,
    /// Nothing follows until every finger is up.
    Ignored,
    /// The mouse was busy or took over. Its events go through meanwhile.
    Yielded,
}

impl Gesture {
    fn label(self) -> &'static str {
        match self {
            Gesture::Idle => "idle",
            Gesture::Pending { .. } => "pending",
            Gesture::ScrollOnly => "scroll_only",
            Gesture::Pan => "pan",
            Gesture::Surface => "surface",
            Gesture::Drag => "drag",
            Gesture::SelectWord => "select_word",
            Gesture::PickUp => "pick_up",
            Gesture::Held => "held",
            Gesture::Ignored => "ignored",
            Gesture::Yielded => "yielded",
        }
    }
}

/// The window's fingers and their gesture.
#[derive(Default)]
pub(super) struct TouchState {
    /// In the order they went down; the first one leads.
    fingers: SmallVec<[Finger; 4]>,
    gesture: Gesture,
    /// Whether the control under the finger has been shown as pressed.
    feedback: bool,
    /// Whether the finger has rested for a long press.
    long_press_done: bool,
    /// How far the scroll went, and when, for the speed at the lift.
    samples: SmallVec<[(Instant, f32); SAMPLES]>,
    /// Where the mouse is while touch has taken the pointer away from it. Its
    /// next click or wheel happens there, even with no move before it.
    mouse_at: Option<PhysicalPosition<f64>>,
}

impl TouchState {
    /// Whether the pointer belongs to a finger, so that mouse motion must not
    /// disturb it. X11 also moves the mouse pointer along with a finger.
    fn owns_pointer(&self) -> bool {
        !self.fingers.is_empty() && self.gesture != Gesture::Yielded
    }

    /// Whether the press being delivered selects the word under it.
    pub(super) fn selects_word(&self) -> bool {
        self.gesture == Gesture::SelectWord
    }

    /// Whether the window will put the pointer back where the mouse rests at
    /// its next click or wheel.
    #[cfg(any(test, feature = "fuzzing"))]
    #[cfg_attr(not(feature = "fuzzing"), allow(dead_code))]
    pub(super) fn mouse_waits(&self) -> bool {
        self.mouse_at.is_some()
    }

    /// The gesture and its fingers, for the debug server's status.
    #[cfg(any(
        test,
        feature = "fuzzing",
        all(debug_assertions, feature = "debug"),
        feature = "debug-instrumentation"
    ))]
    pub(super) fn debug_status(&self) -> Value {
        json!({ "gesture": self.gesture.label(), "fingers": self.fingers.len() })
    }

    fn sample(&mut self, now: Instant, moved: f32) {
        let travel = self.samples.last().map_or(0.0, |(_, travel)| *travel) + moved;
        if let [.., (before, _), last] = self.samples.as_mut_slice() {
            if now.saturating_duration_since(*before) < SAMPLE_GAP {
                *last = (now, travel);
                return;
            }
        }
        if self.samples.len() == SAMPLES {
            self.samples.remove(0);
        }
        self.samples.push((now, travel));
    }

    /// How fast the finger was moving when it lifted, in logical px per second.
    fn velocity(&self, now: Instant) -> f32 {
        let Some(&(last_at, last)) = self.samples.last() else {
            return 0.0;
        };
        if now.saturating_duration_since(last_at) > VELOCITY_REST {
            return 0.0;
        }
        // Back to where the stroke began or last rested. A finger often shifts a
        // little as it lifts, which does not bring a stroke before a rest back.
        let (mut first_at, mut first) = (last_at, last);
        for &(at, travel) in self.samples.iter().rev() {
            if first_at.saturating_duration_since(at) > VELOCITY_REST
                || last_at.saturating_duration_since(at) > VELOCITY_WINDOW
            {
                break;
            }
            (first_at, first) = (at, travel);
        }
        let span = last_at.saturating_duration_since(first_at);
        // Moves that waited in the queue of a busy app all arrive at once and
        // say nothing about speed.
        if span < SAMPLE_GAP {
            return 0.0;
        }
        (last - first) / span.as_secs_f32()
    }
}

impl WindowedApp {
    /// One touch event. `at` is in physical pixels, as winit reports it.
    pub(super) fn on_touch(
        &mut self,
        phase: TouchPhase,
        id: FingerId,
        at: PhysicalPosition<f64>,
    ) -> EventTail {
        let before = self.touch.gesture;
        let tail = match phase {
            TouchPhase::Started => self.finger_down(id, at),
            TouchPhase::Moved => self.finger_moved(id, at),
            TouchPhase::Ended => self.finger_up(id, at),
            TouchPhase::Cancelled => self.finger_cancelled(id),
        };
        self.trace_with("touch", |this| {
            json!({
                "phase": debug_label(phase),
                "finger": id.1,
                "at": point_json(this.to_logical(at)),
                "gesture_before": before.label(),
                "gesture": this.touch.gesture.label(),
            })
        });
        tail
    }

    fn to_logical(&self, at: PhysicalPosition<f64>) -> Point {
        let scale = self.app.scale();
        Point {
            x: at.x as f32 / scale,
            y: at.y as f32 / scale,
        }
    }

    fn redraw_soon(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// What the event loop does between two events of one input: a handler may
    /// have asked for another tree, and the next event acts on that one.
    fn between_events(&mut self, tail: EventTail) {
        if tail == EventTail::Normal {
            self.poll_remount();
        }
    }

    fn move_pointer(&mut self, at: PhysicalPosition<f64>) {
        let tail = self.pointer_moved(at);
        self.between_events(tail);
    }

    fn click_pointer(&mut self, state: ElementState, button: MouseButton) {
        let tail = self.pointer_button(state, button);
        self.between_events(tail);
    }

    fn finger_down(&mut self, id: FingerId, at: PhysicalPosition<f64>) -> EventTail {
        // The window system lost the end of this finger's last touch.
        if self.touch.fingers.iter().any(|finger| finger.id == id) {
            let tail = self.finger_cancelled(id);
            self.between_events(tail);
        }
        self.touch.fingers.push(Finger { id, start: at, at });
        if self.touch.fingers.len() > 1 {
            if matches!(self.touch.gesture, Gesture::Pending { .. }) {
                self.clear_feedback();
                self.touch.gesture = Gesture::ScrollOnly;
            }
            return EventTail::Normal;
        }
        if self.left_pointer_down || !self.raw_pointer_capture.is_empty() {
            self.touch.gesture = Gesture::Yielded;
            return EventTail::Normal;
        }
        self.touch.long_press_done = false;
        // A finger put on moving content stops it, and does nothing else.
        self.touch.gesture = if self.app.stop_touch_scroll() {
            Gesture::ScrollOnly
        } else {
            Gesture::Pending {
                since: self.app.clock_now(),
            }
        };
        if self.cursor_inside {
            self.touch.mouse_at = Some(self.cursor);
            return self.pointer_left();
        }
        EventTail::Normal
    }

    fn finger_moved(&mut self, id: FingerId, at: PhysicalPosition<f64>) -> EventTail {
        let Some(index) = self.touch.fingers.iter().position(|f| f.id == id) else {
            return EventTail::Normal;
        };
        let before = std::mem::replace(&mut self.touch.fingers[index].at, at);
        if index != 0 || before == at {
            return EventTail::Normal;
        }
        let (from, to) = (self.to_logical(before), self.to_logical(at));
        let step = Point {
            x: to.x - from.x,
            y: to.y - from.y,
        };
        match self.touch.gesture {
            Gesture::Pending { .. } | Gesture::ScrollOnly | Gesture::PickUp => self.recognize(),
            Gesture::Pan => self.pan(step.y),
            Gesture::Surface => {
                let _ = self.pan_surface(step);
                EventTail::Normal
            }
            Gesture::Drag | Gesture::SelectWord => self.pointer_moved(at),
            Gesture::Idle | Gesture::Held | Gesture::Ignored | Gesture::Yielded => {
                EventTail::Normal
            }
        }
    }

    fn finger_up(&mut self, id: FingerId, at: PhysicalPosition<f64>) -> EventTail {
        // The lift may carry a position no move reported.
        let moved = self.finger_moved(id, at);
        self.between_events(moved);
        let Some(index) = self.touch.fingers.iter().position(|f| f.id == id) else {
            return EventTail::Normal;
        };
        if index != 0 {
            self.touch.fingers.remove(index);
            return EventTail::Normal;
        }
        let alone = self.touch.fingers.len() == 1;
        let gesture = self.touch.gesture;
        if !alone
            && matches!(
                gesture,
                Gesture::ScrollOnly | Gesture::Pan | Gesture::Surface
            )
        {
            // The next finger leads on from where it is.
            self.touch.fingers.remove(0);
            return moved;
        }
        // Delivered with the finger still down: the press handlers ask whether
        // a finger presses.
        match gesture {
            Gesture::Pending { .. } => self.tap(self.touch.fingers[0].start),
            Gesture::Pan => {
                let velocity = self.touch.velocity(self.app.clock_now());
                schnellui::widgets::fling_touch_scroll(&self.app.widgets, -velocity);
                self.redraw_soon();
            }
            Gesture::Drag => {
                self.click_pointer(ElementState::Released, MouseButton::Left);
            }
            Gesture::SelectWord => self.finish_word_selection(),
            _ => {}
        }
        self.clear_feedback();
        self.touch.fingers.remove(0);
        self.touch.gesture = self.rest();
        if self.cursor_inside && gesture != Gesture::Yielded {
            let left = self.pointer_left();
            self.between_events(left);
        }
        moved
    }

    fn finger_cancelled(&mut self, id: FingerId) -> EventTail {
        let Some(index) = self.touch.fingers.iter().position(|f| f.id == id) else {
            return EventTail::Normal;
        };
        self.cancel_gesture();
        self.touch.fingers.remove(index);
        self.touch.gesture = self.rest();
        EventTail::Normal
    }

    /// What is left of a gesture that ended: nothing, or fingers that no longer
    /// count.
    fn rest(&self) -> Gesture {
        match self.touch.gesture {
            _ if self.touch.fingers.is_empty() => Gesture::Idle,
            Gesture::Yielded => Gesture::Yielded,
            _ => Gesture::Ignored,
        }
    }

    /// Ends the gesture as if it had not happened: what it holds is let go, and
    /// nothing is clicked or dropped.
    fn cancel_gesture(&mut self) {
        self.clear_feedback();
        match self.touch.gesture {
            Gesture::Pan => {
                let _ = self.app.stop_touch_scroll();
            }
            Gesture::Drag | Gesture::SelectWord => {
                self.backdrop_press = None;
                if self.app.abort_drag() {
                    self.redraw_soon();
                }
                self.click_pointer(ElementState::Released, MouseButton::Left);
            }
            _ => {}
        }
        if self.cursor_inside && self.touch.owns_pointer() {
            let left = self.pointer_left();
            self.between_events(left);
        }
        if self.touch.gesture != Gesture::Yielded {
            self.touch.gesture = Gesture::Ignored;
        }
    }

    /// Cancels the gesture and forgets the fingers. What they do from here on
    /// is no input: the window lost the focus or changed under them.
    pub(super) fn reset_touch(&mut self) {
        if self.touch.fingers.is_empty() {
            return;
        }
        self.cancel_gesture();
        self.touch.fingers.clear();
        self.touch.gesture = Gesture::Idle;
    }

    /// The pointer moved. While a finger owns it, only the place is noted.
    /// Returns whether the move is spent.
    pub(super) fn touch_takes_mouse_move(&mut self, at: Option<PhysicalPosition<f64>>) -> bool {
        let owned = self.touch.owns_pointer();
        self.touch.mouse_at = at.filter(|_| owned);
        owned
    }

    /// Whether a finger owns the pointer, so a wheel turned now scrolls nothing.
    pub(super) fn touch_owns_pointer(&self) -> bool {
        self.touch.owns_pointer()
    }

    /// A mouse button or wheel takes the pointer from a finger, stops a fling
    /// and brings the pointer back to where the mouse is.
    pub(super) fn yield_touch_to_mouse(&mut self) {
        if self.touch.owns_pointer() {
            self.cancel_gesture();
            self.touch.gesture = Gesture::Yielded;
        }
        let _ = self.app.stop_touch_scroll();
        if let Some(at) = self.touch.mouse_at.take() {
            if !self.cursor_inside {
                self.move_pointer(at);
            }
        }
    }

    fn clear_feedback(&mut self) {
        if std::mem::take(&mut self.touch.feedback) && self.app.set_active_interaction(None) {
            self.redraw_soon();
        }
    }

    /// Lays out what earlier input changed, so the finger finds things where
    /// they are (as `pointer_button` does).
    fn settle_for_touch(&mut self) {
        if self.app.layout_pending() {
            let _ = self.app.settle_frame();
        }
        self.app.settle_reveal_before_pointer();
    }

    fn hit(&self, p: Point) -> Option<SceneWidgetId> {
        schnellui::widgets::hit_test(&self.app.widgets, self.app.scene(), p)
    }

    /// A left click with the pointer gone again after it.
    fn tap(&mut self, at: PhysicalPosition<f64>) {
        self.settle_for_touch();
        if self.tap_frame(self.to_logical(at)) {
            return;
        }
        self.move_pointer(at);
        self.click_pointer(ElementState::Pressed, MouseButton::Left);
        self.click_pointer(ElementState::Released, MouseButton::Left);
    }

    fn right_click(&mut self, at: PhysicalPosition<f64>) {
        self.move_pointer(at);
        self.click_pointer(ElementState::Pressed, MouseButton::Right);
        self.click_pointer(ElementState::Released, MouseButton::Right);
    }

    /// The lead finger moved with the gesture still open. Past the slop it is a
    /// scroll or a drag, or nothing: a finger that slides off a button does not
    /// click it.
    fn recognize(&mut self) -> EventTail {
        let lead = self.touch.fingers[0];
        let (start, at) = (self.to_logical(lead.start), self.to_logical(lead.at));
        let moved = Point {
            x: at.x - start.x,
            y: at.y - start.y,
        };
        let distance = moved.x.hypot(moved.y);
        if distance <= SLOP {
            return EventTail::Normal;
        }
        self.settle_for_touch();
        self.clear_feedback();
        // The content does not jump by the slop.
        let past = 1.0 - SLOP / distance;
        let past = Point {
            x: moved.x * past,
            y: moved.y * past,
        };
        self.touch.samples.clear();
        let gesture = std::mem::replace(&mut self.touch.gesture, Gesture::Ignored);
        if gesture == Gesture::PickUp {
            let _ = self.app.dismiss_context_menu();
            return self.begin_drag(lead);
        }
        if gesture == Gesture::ScrollOnly {
            return self.begin_pan(start, past.y, None);
        }

        let hit = self.hit(start);
        if let Some((_, menu)) = schnellui::widgets::open_context_menu_nodes(&self.app.widgets) {
            let scene = self.app.scene();
            let on_menu = hit.filter(|&id| schnellui::widgets::is_in_subtree(scene, id, menu));
            let slider = on_menu.and_then(|id| scene.node(id)).map(|node| node.kind)
                == Some(WidgetKind::Slider);
            if slider {
                return self.begin_drag(lead);
            }
            if on_menu.is_none() && self.app.dismiss_context_menu() {
                self.redraw_soon();
            }
            return EventTail::Normal;
        }
        if self.on_frame(start) {
            self.forget_move_press();
            return self.begin_drag(lead);
        }
        let source = hit.and_then(|id| {
            schnellui::widgets::touch_drag_at(&self.app.widgets, self.app.scene(), id)
        });
        if source == Some(TouchDrag::Splitter)
            || schnellui::widgets::scrollbar_thumb_at(&self.app.widgets, self.app.scene(), start)
            || schnellui::widgets::over_dialog_chrome(&self.app.widgets, self.app.scene(), start)
        {
            return self.begin_drag(lead);
        }
        let lists = schnellui::widgets::open_lists(self.app.scene());
        if !lists.is_empty() {
            let over = lists.iter().map(|list| list.popup).find(|&popup| {
                hit.is_some_and(|id| schnellui::widgets::is_in_subtree(self.app.scene(), id, popup))
            });
            if over.is_some() {
                return self.begin_pan(start, past.y, over);
            }
            // Closes them, as a wheel turned elsewhere does.
            if self.app.wheel_on_open_list(start, 0.0) == Some(true) {
                self.redraw_soon();
            }
            return EventTail::Normal;
        }
        let surface = hit.and_then(|id| self.app.focused_input_target_from(id));
        if surface.is_some() && self.pan_surface(past) {
            self.touch.gesture = Gesture::Surface;
            return EventTail::Normal;
        }
        let holds_drag = surface.is_some()
            || source.is_some()
            || hit
                .and_then(|id| self.app.scene().node(id))
                .is_some_and(|node| {
                    matches!(
                        node.kind,
                        WidgetKind::Slider | WidgetKind::TextInput | WidgetKind::TextArea
                    )
                });
        // Viewports scroll up and down only, so a finger moving sideways on
        // something draggable drags it. Moving up or down it scrolls the page,
        // where there is a page to scroll.
        if holds_drag && moved.x.abs() > moved.y.abs() {
            return self.begin_drag(lead);
        }
        let tail = self.begin_pan(start, past.y, None);
        if holds_drag && self.touch.gesture != Gesture::Pan {
            return self.begin_drag(lead);
        }
        tail
    }

    /// Presses the left button where the finger went down and follows it.
    fn begin_drag(&mut self, lead: Finger) -> EventTail {
        self.touch.gesture = Gesture::Drag;
        self.move_pointer(lead.start);
        self.click_pointer(ElementState::Pressed, MouseButton::Left);
        if !self.left_pointer_down {
            // The window system moves or resizes the window from here on.
            self.touch.gesture = Gesture::Ignored;
            return self.pointer_left();
        }
        self.pointer_moved(lead.at)
    }

    /// Takes hold of the viewport under `start`, if one scrolls, and moves it
    /// by the finger's way so far.
    fn begin_pan(&mut self, start: Point, dy: f32, within: Option<SceneWidgetId>) -> EventTail {
        if !self.app.hold_touch_scroll(start, -dy, within) {
            return EventTail::Normal;
        }
        self.touch.gesture = Gesture::Pan;
        self.pan(dy)
    }

    /// The content follows the finger by `dy`.
    fn pan(&mut self, dy: f32) -> EventTail {
        self.touch.sample(self.app.clock_now(), dy);
        self.app.settle_before_scroll();
        if self.app.context_menu_is_open() && self.app.dismiss_context_menu() {
            self.redraw_soon();
        }
        // The viewport went with a replaced branch: take the one there now.
        if !schnellui::widgets::touch_scroll_held(&self.app.widgets) {
            let at = self.to_logical(self.touch.fingers[0].at);
            let _ = self.app.hold_touch_scroll(at, -dy, None);
        }
        if !self.app.pan_touch_scroll(-dy) {
            return EventTail::Normal;
        }
        self.redraw_soon();
        // As a wheel's: a scroll handler may ask for expensive rows, and the
        // moves still queued would ask again.
        EventTail::UpdateDeferred
    }

    /// Hands the finger's movement to the raw surface it went down on as wheel
    /// pixels. Returns whether the surface took it.
    fn pan_surface(&mut self, step: Point) -> bool {
        let start = self.to_logical(self.touch.fingers[0].start);
        let Some(surface) = self
            .hit(start)
            .and_then(|id| self.app.focused_input_target_from(id))
        else {
            return false;
        };
        let result = self.app.dispatch_pointer_to(
            surface,
            start,
            self.held_modifiers(),
            RawPointerAction::Wheel(RawWheelDelta::Pixels {
                x: step.x,
                y: step.y,
            }),
            false,
        );
        let taken = self.apply_focused_input_result(result);
        if taken {
            self.redraw_soon();
        }
        taken
    }

    /// When a resting finger next means something.
    pub(super) fn touch_deadline(&self) -> Option<Instant> {
        let Gesture::Pending { since } = self.touch.gesture else {
            return None;
        };
        if !self.touch.feedback {
            return Some(since + FEEDBACK_DELAY);
        }
        // Past the long press the finger waits for its lift.
        (!self.touch.long_press_done).then_some(since + LONG_PRESS)
    }

    /// Does what a resting finger is due. Returns whether anything was.
    pub(super) fn run_touch_timers(&mut self) -> bool {
        let Gesture::Pending { since } = self.touch.gesture else {
            return false;
        };
        let rested = self.app.clock_now().saturating_duration_since(since);
        let press = rested >= FEEDBACK_DELAY && !self.touch.feedback;
        let long = rested >= LONG_PRESS && !self.touch.long_press_done;
        if !press && !long {
            return false;
        }
        self.settle_for_touch();
        if press {
            self.touch.feedback = true;
            let at = self.to_logical(self.touch.fingers[0].start);
            // The rows of a menu show no press, with the mouse either.
            if !self.app.context_menu_is_open() && !self.on_frame(at) {
                let hit = self.hit(at);
                let _ = self.app.set_active_interaction(hit);
            }
        }
        if long {
            self.touch.long_press_done = true;
            self.long_press();
        }
        self.redraw_soon();
        true
    }

    /// The finger rested: select the word under it, open its context menu, pick
    /// it up or show its tooltip. Where none of these is, it stays a tap.
    fn long_press(&mut self) {
        let lead = self.touch.fingers[0];
        let start = self.to_logical(lead.start);
        if self.app.context_menu_is_open() || self.on_frame(start) {
            return;
        }
        let Some(hit) = self.hit(start) else {
            return;
        };
        let scene = self.app.scene();
        let text = scene
            .node(hit)
            .is_some_and(|node| matches!(node.kind, WidgetKind::TextInput | WidgetKind::TextArea));
        let menu = schnellui::widgets::context_menu_source(&self.app.widgets, scene, hit).is_some()
            || self.app.focused_input_target_from(hit).is_some();
        let draggable = schnellui::widgets::touch_drag_at(&self.app.widgets, scene, hit)
            == Some(TouchDrag::Content);
        let mut above = Some(hit);
        let tooltip = std::iter::from_fn(|| {
            let id = above?;
            above = scene.node(id).and_then(|node| node.parent);
            Some(id)
        })
        .any(|id| schnellui::widgets::hover_tooltip_label(&self.app.widgets, id).is_some());

        if text {
            self.clear_feedback();
            self.touch.gesture = Gesture::SelectWord;
            self.move_pointer(lead.start);
            self.click_pointer(ElementState::Pressed, MouseButton::Left);
        } else if menu {
            self.clear_feedback();
            self.touch.gesture = if draggable {
                Gesture::PickUp
            } else {
                Gesture::Held
            };
            self.right_click(lead.start);
        } else if draggable {
            // It keeps showing as pressed: it is in hand.
            self.touch.gesture = Gesture::PickUp;
        } else if tooltip {
            self.clear_feedback();
            self.touch.gesture = Gesture::Held;
            self.move_pointer(lead.start);
        }
    }

    /// The lift after a long press in a text field: the selection stands, and
    /// the field's menu opens on it.
    fn finish_word_selection(&mut self) {
        let lead = self.touch.fingers[0];
        let field = self.drag_text;
        self.click_pointer(ElementState::Released, MouseButton::Left);
        let on_field = |this: &Self, at| field.is_some() && this.hit(this.to_logical(at)) == field;
        if let Some(at) = [lead.at, lead.start]
            .into_iter()
            .find(|&at| on_field(self, at))
        {
            self.right_click(at);
        }
    }
}

#[cfg(test)]
mod tests;
