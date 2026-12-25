//! Input a person can produce, as proptest strategies, and how a host
//! replays it.

use std::time::Duration;

use proptest::prelude::*;
use schnellui::accesskit_action::{Action, ActionRequest};
use schnellui::accesskit_reexport::TreeId;
use schnellui::scene::{Point, WidgetId, WidgetKind};
use schnellui::testing::fuzz::scrollbars;
use schnellui::App;

use crate::{ClipboardAction, HeadlessHost, HostKey, PointerButton, TouchPhase, THEMES};

/// One input event. Pointer targets are resolved when the op runs, against
/// whatever is on screen then, so a sequence stays meaningful after layout
/// changes and shrinks well.
#[derive(Clone, Debug)]
pub enum Op {
    /// Point at the `n`th actionable widget on screen (wrapping), at its
    /// centre or just inside its top-left corner.
    Aim {
        n: u8,
        corner: bool,
    },
    /// Point anywhere, as fractions of the window.
    Wander(f32, f32),
    Press(PointerButton),
    Release(PointerButton),
    /// A fast click: point at the `n`th actionable widget as `Aim` does, then
    /// press and release `count` times with no frame between any of it. Two
    /// is a double click, three a triple click.
    Click {
        n: u8,
        corner: bool,
        button: PointerButton,
        count: u8,
    },
    /// The same fast click at a fixed point, as fractions of the window. What
    /// [`pinned`] turns a `Click` into, so that several hosts get one point.
    ClickAt {
        x: f32,
        y: f32,
        button: PointerButton,
        count: u8,
    },
    /// A left click on the `n`th actionable widget as the debug server's
    /// `click-at` delivers it: move, press, release, a frame after each.
    TapOn {
        n: u8,
        corner: bool,
    },
    /// The same click at a fixed point, as fractions of the window.
    Tap(f32, f32),
    /// Move to a point of the window and press there, as the debug server's
    /// `press` with a point does.
    PressAt(f32, f32, PointerButton),
    /// Move to a point of the window and release there.
    ReleaseAt(f32, f32, PointerButton),
    /// A whole drag as the debug server's `drag` delivers it: press on the
    /// `n`th actionable widget, move to a point of the window in `steps`
    /// equal steps, release.
    DragFrom {
        n: u8,
        corner: bool,
        to: (f32, f32),
        steps: u8,
        button: PointerButton,
    },
    /// The same drag between two fixed points.
    Drag {
        from: (f32, f32),
        to: (f32, f32),
        steps: u8,
        button: PointerButton,
    },
    Leave,
    Key(HostKey, bool),
    /// A key with Ctrl held (Ctrl+Home, Ctrl+End, Ctrl+arrows).
    Chord(HostKey),
    /// One wheel event at the pointer, in logical pixels, positive scrolling
    /// down. Deltas run from trackpad steps of a pixel or two to a flung
    /// notch.
    Wheel(f32),
    /// `count` wheel events of the same delta in a row, as a flick or a held
    /// notch delivers them.
    WheelBurst(f32, u8),
    /// Move to a point of the window, as fractions of it, then wheel there:
    /// scrolling a viewport the pointer was not resting on.
    WheelAt(f32, f32, f32),
    /// Point at the thumb or track of the `n`th native scrollbar on screen
    /// (wrapping). Press, Wander and Release then drag or page it.
    AimBar {
        n: u8,
        part: BarPart,
    },
    /// A whole drag of the `n`th scrollbar's thumb: press on it, move in three
    /// steps until the thumb's top sits at `to` of its travel while the pointer
    /// drifts `drift` pixels off the track sideways, release.
    DragBar {
        n: u8,
        to: f32,
        drift: f32,
    },
    /// An AccessKit scroll action on the `n`th node on screen (wrapping), or
    /// on the `n`th scroll viewport when `viewport` is set.
    Access {
        n: u8,
        viewport: bool,
        action: ScrollAction,
    },
    /// Resize to fractions of the mounted size.
    Resize(f32, f32),
    Blur,
    Theme(usize),
    /// Let this many milliseconds of virtual time pass, then draw a frame.
    Wait(u32),
    /// Start (`true`) or end a burst: events inside one are handled without
    /// a frame between them, as input faster than the display is.
    Burst(bool),
    /// Draw a frame now, even inside a burst.
    Frame,
    /// Fade to a theme over this many milliseconds.
    ThemeFade(usize, u32),
    /// Copy, cut or paste, as the clipboard shortcuts do.
    Clipboard(ClipboardAction),
    /// A left click on the `n`th actionable widget with Shift and Ctrl held
    /// as given: extending a selection, adding to one.
    ModClick {
        n: u8,
        corner: bool,
        shift: bool,
        ctrl: bool,
    },
    /// The same click at a fixed point, as fractions of the window.
    ModClickAt {
        x: f32,
        y: f32,
        shift: bool,
        ctrl: bool,
    },
    /// A key with Ctrl and Shift held (Ctrl+Shift+arrows select by word).
    ShiftChord(HostKey),
    /// An input-method event: composing text, committing it, cancelling.
    Ime(ImeOp),
    /// The window loses (`false`) or regains keyboard focus, as when
    /// another window is raised over it mid-gesture.
    WindowFocus(bool),
    /// The window system reports a new scale factor, as when the window is
    /// moved to another monitor; the host starts on the app's own scale.
    ScaleFactor(f32),
    /// Point at the centre of the `n`th node on screen (wrapping), whether
    /// or not it acts: a label, a splitter, a dialog's title bar, a scrim.
    AimAny {
        n: u8,
    },
    /// A left-button drag from the centre of the `n`th node on screen to a
    /// point of the window, in `steps` equal moves: tab reorders, splitter
    /// and dialog drags, text selection across controls.
    DragAny {
        n: u8,
        to: (f32, f32),
        steps: u8,
    },
    /// One event of one finger at a point of the window. Fingers go down and
    /// up in any order, and events of a finger that is not down do nothing.
    Touch {
        finger: u8,
        phase: TouchPhase,
        x: f32,
        y: f32,
    },
    /// A finger goes down on the `n`th actionable widget.
    TouchOn {
        finger: u8,
        n: u8,
        corner: bool,
    },
    /// Taps on the `n`th actionable widget: `count` of them, each held for
    /// `hold` milliseconds. Held long enough, a tap is a long press.
    TouchTapOn {
        n: u8,
        corner: bool,
        count: u8,
        hold: u32,
    },
    /// The same taps at a fixed point, as fractions of the window.
    TouchTap {
        x: f32,
        y: f32,
        count: u8,
        hold: u32,
    },
    /// A finger's whole stroke from the centre of the `n`th node on screen.
    SwipeFrom {
        n: u8,
        to: (f32, f32),
        stroke: Stroke,
    },
    /// The same stroke between two fixed points.
    Swipe {
        from: (f32, f32),
        to: (f32, f32),
        stroke: Stroke,
    },
}

/// How a finger moves in a stroke, all in milliseconds of virtual time.
#[derive(Clone, Copy, Debug)]
pub struct Stroke {
    /// How long it rests before it moves. Past the long press it picks things
    /// up or extends a selection.
    pub rest: u32,
    /// How many moves it makes, and the time before each.
    pub steps: u8,
    pub pace: u32,
    /// How long it rests before it lifts. Long enough, nothing flings.
    pub settle: u32,
    /// The window system takes the finger away instead of a lift.
    pub cancel: bool,
}

/// What an input method sends.
#[derive(Clone, Copy, Debug)]
pub enum ImeOp {
    Enable,
    Disable,
    /// Composing text, with the cursor or selected range inside it in bytes.
    Preedit(&'static str, Option<(usize, usize)>),
    Commit(&'static str),
}

impl ImeOp {
    fn event(self) -> schnellui::RawImeEvent {
        match self {
            ImeOp::Enable => schnellui::RawImeEvent::Enabled,
            ImeOp::Disable => schnellui::RawImeEvent::Disabled,
            ImeOp::Preedit(text, cursor) => schnellui::RawImeEvent::Preedit {
                text: text.to_owned(),
                cursor,
            },
            ImeOp::Commit(text) => schnellui::RawImeEvent::Commit(text.to_owned()),
        }
    }
}

/// Where on a scrollbar a pointer is aimed.
#[derive(Clone, Copy, Debug)]
pub enum BarPart {
    Thumb,
    /// The track between its top and the thumb.
    Above,
    /// The track between the thumb and its bottom.
    Below,
}

/// The AccessKit scroll actions.
#[derive(Clone, Copy, Debug)]
pub enum ScrollAction {
    Up,
    Down,
    IntoView,
}

impl ScrollAction {
    fn action(self) -> Action {
        match self {
            ScrollAction::Up => Action::ScrollUp,
            ScrollAction::Down => Action::ScrollDown,
            ScrollAction::IntoView => Action::ScrollIntoView,
        }
    }
}

/// A wheel delta a person can produce: a trackpad step, a notch of one or
/// more lines, or a hard fling.
fn wheel_delta() -> impl Strategy<Value = f32> {
    let magnitude = prop_oneof![
        3 => 1.0f32..12.0,
        3 => prop_oneof![Just(48.0f32), Just(96.0), Just(144.0)],
        1 => 200.0f32..2000.0,
    ];
    (magnitude, any::<bool>()).prop_map(|(m, up)| if up { -m } else { m })
}

fn scroll_key() -> impl Strategy<Value = HostKey> {
    prop_oneof![
        Just(HostKey::PageUp),
        Just(HostKey::PageDown),
        Just(HostKey::Home),
        Just(HostKey::End),
        Just(HostKey::Up),
        Just(HostKey::Down),
        Just(HostKey::Space),
        Just(HostKey::Tab),
    ]
}

/// Input that scrolls, at fixed points of the window or by viewport number:
/// nothing in it depends on where the previous input moved the content, so
/// pace properties can replay it.
fn scroll_input_fixed() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => wheel_delta().prop_map(Op::Wheel),
        1 => (wheel_delta(), 2u8..12).prop_map(|(d, n)| Op::WheelBurst(d, n)),
        2 => (0.0f32..1.0, 0.0f32..1.0, wheel_delta()).prop_map(|(x, y, d)| Op::WheelAt(x, y, d)),
        3 => (scroll_key(), proptest::bool::weighted(0.2)).prop_map(|(k, shift)| Op::Key(k, shift)),
        1 => scroll_key().prop_map(Op::Chord),
        2 => (any::<u8>(), prop_oneof![Just(ScrollAction::Up), Just(ScrollAction::Down), Just(ScrollAction::IntoView)])
            .prop_map(|(n, action)| Op::Access { n, viewport: true, action }),
    ]
}

/// Input that scrolls, including targets chosen from what is on screen when
/// it runs: scrollbars and any node.
fn scroll_input() -> impl Strategy<Value = Op> {
    let part = prop_oneof![
        Just(BarPart::Thumb),
        Just(BarPart::Above),
        Just(BarPart::Below)
    ];
    prop_oneof![
        6 => scroll_input_fixed(),
        2 => (any::<u8>(), part).prop_map(|(n, part)| Op::AimBar { n, part }),
        2 => (any::<u8>(), 0.0f32..1.0, -80.0f32..80.0).prop_map(|(n, to, drift)| Op::DragBar { n, to, drift }),
        2 => (any::<u8>(), prop_oneof![Just(ScrollAction::Up), Just(ScrollAction::Down), Just(ScrollAction::IntoView)])
            .prop_map(|(n, action)| Op::Access { n, viewport: false, action }),
    ]
}

fn clipboard() -> impl Strategy<Value = Op> {
    prop_oneof![
        Just(ClipboardAction::Copy),
        Just(ClipboardAction::Cut),
        Just(ClipboardAction::Paste),
    ]
    .prop_map(Op::Clipboard)
}

fn key() -> impl Strategy<Value = HostKey> {
    prop_oneof![
        Just(HostKey::Tab),
        Just(HostKey::Enter),
        Just(HostKey::Space),
        Just(HostKey::Backspace),
        Just(HostKey::Delete),
        Just(HostKey::Left),
        Just(HostKey::Right),
        Just(HostKey::Up),
        Just(HostKey::Down),
        Just(HostKey::Home),
        Just(HostKey::End),
        Just(HostKey::PageUp),
        Just(HostKey::PageDown),
        Just(HostKey::Escape),
        Just(HostKey::SelectAll),
        Just(HostKey::Undo),
        Just(HostKey::Redo),
        // Typed text as the window host delivers it: it never passes a
        // control character on as text. Besides single letters, a key can
        // deliver a cluster (a decomposed accent, an emoji with a skin
        // tone), right-to-left letters and wide CJK ones.
        prop_oneof![
            8 => prop_oneof![Just("x"), Just("W"), Just(" "), Just("é")],
            1 => prop_oneof![
                Just("e\u{301}"),
                Just("👍🏽"),
                Just("שלום"),
                Just("中文"),
                Just("ab"),
                Just("\u{200d}"),
            ],
        ]
        .prop_map(|text| HostKey::Text(text.to_owned())),
    ]
}

/// What an input method sends while a person composes text: a growing
/// preedit with its cursor, a selected clause, an empty preedit that
/// cancels, a commit, and the method turned on and off.
fn ime() -> impl Strategy<Value = Op> {
    prop_oneof![
        1 => Just(ImeOp::Enable),
        1 => Just(ImeOp::Disable),
        2 => Just(ImeOp::Preedit("k", Some((1, 1)))),
        2 => Just(ImeOp::Preedit("かな", Some((6, 6)))),
        1 => Just(ImeOp::Preedit("かな漢字", Some((6, 12)))),
        1 => Just(ImeOp::Preedit("ab", None)),
        2 => Just(ImeOp::Preedit("", None)),
        2 => Just(ImeOp::Commit("仮名")),
        1 => Just(ImeOp::Commit("é")),
    ]
    .prop_map(Op::Ime)
}

/// A click with Shift, Ctrl or both held.
fn mod_click() -> impl Strategy<Value = Op> {
    (
        any::<u8>(),
        any::<bool>(),
        prop_oneof![Just((true, false)), Just((false, true)), Just((true, true))],
    )
        .prop_map(|(n, corner, (shift, ctrl))| Op::ModClick {
            n,
            corner,
            shift,
            ctrl,
        })
}

/// How long a finger rests: not at all, long enough to show the press, about
/// as long as a long press takes, or longer.
fn hold() -> impl Strategy<Value = u32> {
    prop_oneof![4 => Just(0u32), 2 => 1u32..450, 1 => 450u32..550, 2 => 550u32..900]
}

fn stroke() -> impl Strategy<Value = Stroke> {
    (
        hold(),
        1u8..8,
        prop_oneof![1 => Just(0u32), 6 => 4u32..40, 1 => 40u32..200],
        prop_oneof![2 => Just(0u32), 1 => 0u32..200],
        proptest::bool::weighted(0.1),
    )
        .prop_map(|(rest, steps, pace, settle, cancel)| Stroke {
            rest,
            steps,
            pace,
            settle,
            cancel,
        })
}

fn touch_tap() -> impl Strategy<Value = Op> {
    let count = prop_oneof![4 => Just(1u8), 1 => Just(2u8), 1 => Just(3u8)];
    (any::<u8>(), any::<bool>(), count, hold()).prop_map(|(n, corner, count, hold)| {
        Op::TouchTapOn {
            n,
            corner,
            count,
            hold,
        }
    })
}

fn swipe() -> impl Strategy<Value = Op> {
    let spot = || (0.0f32..1.0, 0.0f32..1.0);
    prop_oneof![
        3 => (any::<u8>(), spot(), stroke()).prop_map(|(n, to, stroke)| Op::SwipeFrom { n, to, stroke }),
        1 => (spot(), spot(), stroke()).prop_map(|(from, to, stroke)| Op::Swipe { from, to, stroke }),
    ]
}

/// Single finger events, for gestures that mix with each other and with the
/// mouse, the keys and rebuilds.
pub(crate) fn finger() -> impl Strategy<Value = Op> {
    let phase = prop_oneof![
        3 => Just(TouchPhase::Down),
        5 => Just(TouchPhase::Move),
        3 => Just(TouchPhase::Up),
        1 => Just(TouchPhase::Cancel),
    ];
    let id = || prop_oneof![4 => Just(0u8), 2 => Just(1u8), 1 => Just(2u8)];
    prop_oneof![
        3 => (id(), phase, 0.0f32..1.0, 0.0f32..1.0)
            .prop_map(|(finger, phase, x, y)| Op::Touch { finger, phase, x, y }),
        1 => (id(), any::<u8>(), any::<bool>())
            .prop_map(|(finger, n, corner)| Op::TouchOn { finger, n, corner }),
    ]
}

/// A fast stroke up or down the window that lifts while it moves.
pub fn flick() -> impl Strategy<Value = Op> {
    (0.0f32..1.0, 0.0f32..1.0, 0.0f32..1.0, 2u8..8, 6u32..24).prop_map(
        |(x, from, to, steps, pace)| Op::Swipe {
            from: (x, from),
            to: (x, to),
            stroke: Stroke {
                rest: 0,
                steps,
                pace,
                settle: 0,
                cancel: false,
            },
        },
    )
}

/// What fingers do on a touch screen: taps, long presses, scrolls, flicks and
/// drags, and loose events of up to three fingers.
pub fn touch() -> impl Strategy<Value = Op> {
    prop_oneof![2 => touch_tap(), 3 => swipe(), 3 => finger()]
}

/// Whole gestures that leave nothing moving, so that what follows does not
/// depend on when it comes.
fn touch_at_rest() -> impl Strategy<Value = Op> {
    prop_oneof![touch_tap(), swipe()].prop_map(|op| match op {
        Op::SwipeFrom { n, to, stroke } => Op::SwipeFrom {
            n,
            to,
            stroke: Stroke {
                settle: 100,
                ..stroke
            },
        },
        Op::Swipe { from, to, stroke } => Op::Swipe {
            from,
            to,
            stroke: Stroke {
                settle: 100,
                ..stroke
            },
        },
        other => other,
    })
}

/// Ops that only some of the properties replay, mixed into all of them: a
/// modified click, a Ctrl+Shift chord, input-method events, the window
/// losing focus, and pointing at or dragging from anything on screen.
fn extra() -> impl Strategy<Value = Op> {
    prop_oneof![
        2 => any::<u8>().prop_map(|n| Op::AimAny { n }),
        2 => (any::<u8>(), (0.0f32..1.0, 0.0f32..1.0), 1u8..8)
            .prop_map(|(n, to, steps)| Op::DragAny { n, to, steps }),
        2 => mod_click(),
        1 => prop_oneof![
            Just(HostKey::Left),
            Just(HostKey::Right),
            Just(HostKey::Home),
            Just(HostKey::End),
        ]
        .prop_map(Op::ShiftChord),
        3 => ime(),
        1 => any::<bool>().prop_map(Op::WindowFocus),
        1 => prop_oneof![Just(1.0f32), Just(1.25), Just(1.5), Just(2.0)].prop_map(Op::ScaleFactor),
    ]
}

/// A fast click on a widget: mostly the left button, once, twice or three
/// times.
fn click() -> impl Strategy<Value = Op> {
    let button = prop_oneof![6 => Just(PointerButton::Left), 1 => Just(PointerButton::Right)];
    let count = prop_oneof![3 => Just(1u8), 2 => Just(2u8), 1 => Just(3u8)];
    (any::<u8>(), any::<bool>(), button, count).prop_map(|(n, corner, button, count)| Op::Click {
        n,
        corner,
        button,
        count,
    })
}

/// Any single op, weighted towards pointing and pressing.
pub fn op() -> impl Strategy<Value = Op> {
    let button = prop_oneof![4 => Just(PointerButton::Left), 1 => Just(PointerButton::Right)];
    prop_oneof![
        4 => click(),
        8 => (any::<u8>(), any::<bool>()).prop_map(|(n, corner)| Op::Aim { n, corner }),
        2 => (0.0f32..1.0, 0.0f32..1.0).prop_map(|(x, y)| Op::Wander(x, y)),
        4 => button.clone().prop_map(Op::Press),
        4 => button.prop_map(Op::Release),
        1 => Just(Op::Leave),
        6 => (key(), proptest::bool::weighted(0.2)).prop_map(|(k, shift)| Op::Key(k, shift)),
        6 => scroll_input(),
        1 => (0.2f32..1.3, 0.2f32..1.3).prop_map(|(w, h)| Op::Resize(w, h)),
        1 => Just(Op::Blur),
        1 => (0..THEMES.len()).prop_map(Op::Theme),
        1 => clipboard(),
        3 => extra(),
        6 => touch(),
    ]
}

/// Any op, or one that changes the pace: waits short and long, bursts of
/// input with no frame between events, forced frames and theme fades.
pub fn timed_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => op(),
        1 => prop_oneof![0u32..20, 20u32..250, 250u32..1500].prop_map(Op::Wait),
        1 => any::<bool>().prop_map(Op::Burst),
        1 => Just(Op::Frame),
        1 => (0..THEMES.len(), prop_oneof![Just(0u32), 50u32..600]).prop_map(|(i, ms)| Op::ThemeFade(i, ms)),
    ]
}

/// A sequence of up to `max` timed ops.
pub fn timed_ops(max: usize) -> impl Strategy<Value = Vec<Op>> {
    proptest::collection::vec(timed_op(), 1..max)
}

/// Keyboard and pointer input for the pace properties, which replay it at
/// different speeds: keys, typing, pointing at fixed points of the window,
/// and fast clicks on widgets. A click is aimed once, by the slowest replay,
/// and [`pinned`] to that point for the others.
pub fn pace_op() -> impl Strategy<Value = Op> {
    let button = prop_oneof![4 => Just(PointerButton::Left), 1 => Just(PointerButton::Right)];
    prop_oneof![
        3 => click(),
        3 => (0.0f32..1.0, 0.0f32..1.0).prop_map(|(x, y)| Op::Wander(x, y)),
        2 => button.clone().prop_map(Op::Press),
        2 => button.prop_map(Op::Release),
        1 => Just(Op::Leave),
        6 => (key(), proptest::bool::weighted(0.2)).prop_map(|(k, shift)| Op::Key(k, shift)),
        3 => scroll_input_fixed(),
        1 => Just(Op::Blur),
        1 => clipboard(),
        2 => extra(),
        3 => touch_at_rest(),
    ]
}

/// Input for the route property, which replays it through the window host's
/// handlers and through the debug server's commands: everything the debug
/// server has a pointer command for, with keys, wheel and waits between.
/// Every event gets its own frame, since a debug command always draws one.
pub fn route_op() -> impl Strategy<Value = Op> {
    let button = || prop_oneof![4 => Just(PointerButton::Left), 1 => Just(PointerButton::Right)];
    let spot = || (0.0f32..1.0, 0.0f32..1.0);
    prop_oneof![
        3 => (any::<u8>(), any::<bool>()).prop_map(|(n, corner)| Op::Aim { n, corner }),
        2 => spot().prop_map(|(x, y)| Op::Wander(x, y)),
        2 => button().prop_map(Op::Press),
        2 => button().prop_map(Op::Release),
        1 => (spot(), button()).prop_map(|((x, y), b)| Op::PressAt(x, y, b)),
        1 => (spot(), button()).prop_map(|((x, y), b)| Op::ReleaseAt(x, y, b)),
        5 => (any::<u8>(), any::<bool>()).prop_map(|(n, corner)| Op::TapOn { n, corner }),
        2 => spot().prop_map(|(x, y)| Op::Tap(x, y)),
        3 => (any::<u8>(), any::<bool>(), spot(), 1u8..6, button()).prop_map(
            |(n, corner, to, steps, button)| Op::DragFrom { n, corner, to, steps, button }
        ),
        1 => Just(Op::Leave),
        5 => (key(), proptest::bool::weighted(0.2)).prop_map(|(k, shift)| Op::Key(k, shift)),
        2 => scroll_input_fixed(),
        5 => touch(),
        1 => Just(Op::Blur),
        1 => clipboard(),
        1 => prop_oneof![0u32..20, 20u32..250, 250u32..1500].prop_map(Op::Wait),
    ]
}

/// A sequence of up to `max` ops.
pub fn ops(max: usize) -> impl Strategy<Value = Vec<Op>> {
    proptest::collection::vec(op(), 1..max)
}

/// Every visible node with a layout, in tree order, or only the scroll
/// viewports among them.
fn on_screen(app: &App, viewports_only: bool) -> Vec<WidgetId> {
    let scene = app.scene();
    let mut out = Vec::new();
    let mut stack: Vec<WidgetId> = scene.root().into_iter().collect();
    while let Some(id) = stack.pop() {
        if !scene.is_visible(id) {
            continue;
        }
        let Some(node) = scene.node(id) else { continue };
        stack.extend(node.children.iter().rev().copied());
        let laid = scene
            .layout(id)
            .is_some_and(|l| l.rect.width > 0.0 && l.rect.height > 0.0);
        if !viewports_only && laid || node.kind == WidgetKind::Scroll {
            out.push(id);
        }
    }
    out
}

/// Visible widgets with at least one accessibility action, in tree order.
pub fn actionable(app: &App) -> Vec<WidgetId> {
    let scene = app.scene();
    let mut out = Vec::new();
    let mut stack: Vec<WidgetId> = scene.root().into_iter().collect();
    while let Some(id) = stack.pop() {
        if !scene.is_visible(id) {
            continue;
        }
        if let Some(node) = scene.node(id) {
            stack.extend(node.children.iter().rev().copied());
        }
        let acts = scene.a11y(id).is_some_and(|a| a.actions != 0);
        let laid = scene
            .layout(id)
            .is_some_and(|l| l.rect.width > 0.0 && l.rect.height > 0.0);
        if acts && laid {
            out.push(id);
        }
    }
    out
}

/// Where `Aim { n, corner }` points in `app`: the centre (or a point just
/// inside the top-left corner) of the `n`th actionable widget, wrapping.
/// `None` when nothing is laid out to aim at.
pub fn aim_point(app: &App, n: u8, corner: bool) -> Option<Point> {
    let targets = actionable(app);
    if targets.is_empty() {
        return None;
    }
    let id = targets[n as usize % targets.len()];
    let r = app.scene().layout(id)?.rect;
    Some(if corner {
        Point {
            x: r.x + 2.0,
            y: r.y + 2.0,
        }
    } else {
        Point {
            x: r.x + r.width / 2.0,
            y: r.y + r.height / 2.0,
        }
    })
}

/// The centre of the `n`th node on screen with a box (wrapping), acting or
/// not. `None` when nothing is laid out.
pub fn any_point(app: &App, n: u8) -> Option<Point> {
    let targets = on_screen(app, false);
    let size = app.size();
    let window = schnellui::scene::Rect::new(0.0, 0.0, size.width, size.height);
    let boxes: Vec<_> = targets
        .into_iter()
        .filter_map(|id| app.scene().layout(id).map(|l| l.rect))
        .filter(|r| !r.intersect(&window).is_empty())
        .collect();
    if boxes.is_empty() {
        return None;
    }
    let r = boxes[n as usize % boxes.len()];
    Some(Point {
        x: r.x + r.width / 2.0,
        y: r.y + r.height / 2.0,
    })
}

/// `op` with its target resolved against what `app` shows now: an `Aim`
/// becomes a `Wander` and a `Click` a `ClickAt`, so every host that replays
/// the result points at the same place whatever its own layout says. `None`
/// when the op aims and nothing is laid out to aim at. Other ops come back
/// unchanged.
pub fn pinned(app: &App, op: &Op) -> Option<Op> {
    let size = app.size();
    Some(match *op {
        Op::Aim { n, corner } => {
            let p = aim_point(app, n, corner)?;
            Op::Wander(p.x / size.width, p.y / size.height)
        }
        Op::Click {
            n,
            corner,
            button,
            count,
        } => {
            let p = aim_point(app, n, corner)?;
            Op::ClickAt {
                x: p.x / size.width,
                y: p.y / size.height,
                button,
                count,
            }
        }
        Op::TapOn { n, corner } => {
            let p = aim_point(app, n, corner)?;
            Op::Tap(p.x / size.width, p.y / size.height)
        }
        Op::AimAny { n } => {
            let p = any_point(app, n)?;
            Op::Wander(p.x / size.width, p.y / size.height)
        }
        Op::DragAny { n, to, steps } => {
            let p = any_point(app, n)?;
            Op::Drag {
                from: (p.x / size.width, p.y / size.height),
                to,
                steps,
                button: PointerButton::Left,
            }
        }
        Op::ModClick {
            n,
            corner,
            shift,
            ctrl,
        } => {
            let p = aim_point(app, n, corner)?;
            Op::ModClickAt {
                x: p.x / size.width,
                y: p.y / size.height,
                shift,
                ctrl,
            }
        }
        Op::AimBar { n, part } => {
            let p = bar_point(app, n, part)?;
            Op::Wander(p.x / size.width, p.y / size.height)
        }
        Op::DragBar { n, to, drift } => {
            let (from, to) = bar_drag(app, n, to, drift)?;
            Op::Drag {
                from: (from.x / size.width, from.y / size.height),
                to: (to.x / size.width, to.y / size.height),
                steps: 3,
                button: PointerButton::Left,
            }
        }
        Op::DragFrom {
            n,
            corner,
            to,
            steps,
            button,
        } => {
            let p = aim_point(app, n, corner)?;
            Op::Drag {
                from: (p.x / size.width, p.y / size.height),
                to,
                steps,
                button,
            }
        }
        Op::TouchOn { finger, n, corner } => {
            let p = aim_point(app, n, corner)?;
            Op::Touch {
                finger,
                phase: TouchPhase::Down,
                x: p.x / size.width,
                y: p.y / size.height,
            }
        }
        Op::TouchTapOn {
            n,
            corner,
            count,
            hold,
        } => {
            let p = aim_point(app, n, corner)?;
            Op::TouchTap {
                x: p.x / size.width,
                y: p.y / size.height,
                count,
                hold,
            }
        }
        Op::SwipeFrom { n, to, stroke } => {
            let p = any_point(app, n)?;
            Op::Swipe {
                from: (p.x / size.width, p.y / size.height),
                to,
                stroke,
            }
        }
        ref other => other.clone(),
    })
}

/// Whether `op` presses something, with a button or a finger.
pub fn presses(op: &Op) -> bool {
    matches!(
        op,
        Op::Press(_)
            | Op::Click { .. }
            | Op::ClickAt { .. }
            | Op::ModClick { .. }
            | Op::ModClickAt { .. }
            | Op::DragAny { .. }
            | Op::DragFrom { .. }
            | Op::Drag { .. }
            | Op::Touch { .. }
            | Op::TouchOn { .. }
            | Op::TouchTapOn { .. }
            | Op::TouchTap { .. }
            | Op::SwipeFrom { .. }
            | Op::Swipe { .. }
    )
}

/// The finger the whole gestures use, one the loose events never do.
const GESTURE_FINGER: u64 = 9;

fn swipe_between(host: &mut HeadlessHost, from: Point, to: Point, stroke: Stroke) {
    let ms = |ms: u32| Duration::from_millis(u64::from(ms));
    let wait = |host: &mut HeadlessHost, time: u32| {
        if time > 0 {
            host.advance(ms(time));
        }
    };
    host.touch(TouchPhase::Down, GESTURE_FINGER, from);
    wait(host, stroke.rest);
    for step in 1..=stroke.steps {
        wait(host, stroke.pace);
        let t = f32::from(step) / f32::from(stroke.steps);
        host.touch(
            TouchPhase::Move,
            GESTURE_FINGER,
            Point {
                x: from.x + (to.x - from.x) * t,
                y: from.y + (to.y - from.y) * t,
            },
        );
    }
    wait(host, stroke.settle);
    let end = if stroke.cancel {
        TouchPhase::Cancel
    } else {
        TouchPhase::Up
    };
    host.touch(end, GESTURE_FINGER, to);
}

/// Where a drag of the `n`th native scrollbar's thumb (wrapping) starts and
/// ends: on the thumb's centre, and where that centre should end up for the
/// thumb's top to sit at `to` of its travel, `drift` pixels off the track.
fn bar_drag(app: &App, n: u8, to: f32, drift: f32) -> Option<(Point, Point)> {
    let bars = scrollbars(app);
    if bars.is_empty() {
        return None;
    }
    let bar = bars[n as usize % bars.len()];
    let (track, thumb) = (bar.track, bar.thumb);
    let x = track.x + track.width / 2.0;
    let start = Point {
        x,
        y: thumb.y + thumb.height / 2.0,
    };
    let travel = (track.height - thumb.height).max(0.0);
    let end = Point {
        x: x + drift,
        y: track.y + thumb.height / 2.0 + travel * to,
    };
    Some((start, end))
}

/// The point on the thumb or track of the `n`th native scrollbar on screen
/// (wrapping) that `part` names. A part the thumb leaves no room for falls
/// back to the thumb.
fn bar_point(app: &App, n: u8, part: BarPart) -> Option<Point> {
    let bars = scrollbars(app);
    if bars.is_empty() {
        return None;
    }
    let bar = bars[n as usize % bars.len()];
    let (track, thumb) = (bar.track, bar.thumb);
    let x = track.x + track.width / 2.0;
    let y = match part {
        BarPart::Thumb => thumb.y + thumb.height / 2.0,
        BarPart::Above if thumb.y > track.y + 2.0 => (track.y + thumb.y) / 2.0,
        BarPart::Below if thumb.bottom() < track.bottom() - 2.0 => {
            (thumb.bottom() + track.bottom()) / 2.0
        }
        _ => thumb.y + thumb.height / 2.0,
    };
    Some(Point { x, y })
}

/// Moves to `p` and clicks `count` times there, all inside one display frame.
/// A host that was drawing after every event draws once at the end.
pub fn fast_click(host: &mut HeadlessHost, p: Point, button: PointerButton, count: u8) {
    let drawing = !host.batching();
    host.set_batching(true);
    host.pointer_move(p);
    for _ in 0..count {
        host.press(button);
        host.release(button);
    }
    if drawing {
        host.set_batching(false);
    }
}

/// The point of the window that the fractions `fx`, `fy` name.
fn spot(host: &HeadlessHost, fx: f32, fy: f32) -> Point {
    let size = host.app().size();
    Point {
        x: size.width * fx,
        y: size.height * fy,
    }
}

/// Replays one op. `plain` hosts get the undecorated version of a theme.
pub fn apply(host: &mut HeadlessHost, op: &Op, mounted: (u32, u32), plain: bool) {
    match op {
        Op::TapOn { .. }
        | Op::DragFrom { .. }
        | Op::AimAny { .. }
        | Op::DragAny { .. }
        | Op::TouchOn { .. }
        | Op::TouchTapOn { .. }
        | Op::SwipeFrom { .. } => {
            if let Some(op) = pinned(host.app(), op) {
                apply(host, &op, mounted, plain);
            }
        }
        Op::Touch {
            finger,
            phase,
            x,
            y,
        } => {
            let p = spot(host, *x, *y);
            host.touch(*phase, u64::from(*finger), p);
        }
        Op::TouchTap { x, y, count, hold } => {
            let p = spot(host, *x, *y);
            for _ in 0..*count {
                host.touch(TouchPhase::Down, GESTURE_FINGER, p);
                if *hold > 0 {
                    host.advance(Duration::from_millis(u64::from(*hold)));
                }
                host.touch(TouchPhase::Up, GESTURE_FINGER, p);
            }
        }
        Op::Swipe { from, to, stroke } => {
            let (from, to) = (spot(host, from.0, from.1), spot(host, to.0, to.1));
            swipe_between(host, from, to, *stroke);
        }
        Op::Tap(x, y) => {
            let p = spot(host, *x, *y);
            host.click_at(p);
        }
        Op::PressAt(x, y, button) => {
            let p = spot(host, *x, *y);
            host.press_at(p, *button);
        }
        Op::ReleaseAt(x, y, button) => {
            let p = spot(host, *x, *y);
            host.release_at(p, *button);
        }
        Op::Drag {
            from,
            to,
            steps,
            button,
        } => {
            let (from, to) = (spot(host, from.0, from.1), spot(host, to.0, to.1));
            host.drag(from, to, u32::from(*steps), *button);
        }
        Op::Aim { n, corner } => {
            if let Some(p) = aim_point(host.app(), *n, *corner) {
                host.pointer_move(p);
            }
        }
        Op::Wander(fx, fy) => {
            let size = host.app().size();
            host.pointer_move(Point {
                x: size.width * fx,
                y: size.height * fy,
            });
        }
        Op::Press(button) => host.press(*button),
        Op::Release(button) => host.release(*button),
        Op::Click {
            n,
            corner,
            button,
            count,
        } => {
            if let Some(p) = aim_point(host.app(), *n, *corner) {
                fast_click(host, p, *button, *count);
            }
        }
        Op::ClickAt {
            x,
            y,
            button,
            count,
        } => {
            let size = host.app().size();
            fast_click(
                host,
                Point {
                    x: size.width * x,
                    y: size.height * y,
                },
                *button,
                *count,
            );
        }
        Op::ModClick {
            n,
            corner,
            shift,
            ctrl,
        } => {
            if let Some(p) = aim_point(host.app(), *n, *corner) {
                host.set_modifiers(*shift, *ctrl);
                fast_click(host, p, PointerButton::Left, 1);
                host.set_modifiers(false, false);
            }
        }
        Op::ModClickAt { x, y, shift, ctrl } => {
            let p = spot(host, *x, *y);
            host.set_modifiers(*shift, *ctrl);
            fast_click(host, p, PointerButton::Left, 1);
            host.set_modifiers(false, false);
        }
        Op::ShiftChord(key) => host.key(key, true, true),
        Op::Ime(ime) => host.ime(ime.event()),
        Op::WindowFocus(focused) => host.window_focus(*focused),
        Op::ScaleFactor(factor) => host.scale_factor_changed(f64::from(*factor)),
        Op::Leave => host.pointer_leave(),
        Op::Key(key, shift) => host.key(key, *shift, false),
        Op::Chord(key) => host.key(key, false, true),
        Op::Wheel(dy) => host.wheel(*dy),
        Op::WheelBurst(dy, count) => {
            for _ in 0..*count {
                host.wheel(*dy);
            }
        }
        Op::WheelAt(fx, fy, dy) => {
            let size = host.app().size();
            host.wheel_at(
                Point {
                    x: size.width * fx,
                    y: size.height * fy,
                },
                *dy,
            );
        }
        Op::AimBar { n, part } => {
            if let Some(p) = bar_point(host.app(), *n, *part) {
                host.pointer_move(p);
            }
        }
        Op::DragBar { n, to, drift } => {
            if host.held() {
                return;
            }
            let Some((start, end)) = bar_drag(host.app(), *n, *to, *drift) else {
                return;
            };
            host.pointer_move(start);
            host.press(PointerButton::Left);
            for step in 1..=3 {
                let t = step as f32 / 3.0;
                host.pointer_move(Point {
                    x: start.x + (end.x - start.x) * t,
                    y: start.y + (end.y - start.y) * t,
                });
            }
            host.release(PointerButton::Left);
        }
        Op::Access {
            n,
            viewport,
            action,
        } => {
            let targets = on_screen(host.app(), *viewport);
            if targets.is_empty() {
                return;
            }
            let id = targets[*n as usize % targets.len()];
            host.dispatch_action(&ActionRequest {
                action: action.action(),
                target_tree: TreeId::ROOT,
                target_node: schnellui::a11y::to_access_id(id),
                data: None,
            });
        }
        Op::Resize(fw, fh) => host.resize(
            (mounted.0 as f32 * fw).round().max(crate::curve::MIN.0),
            (mounted.1 as f32 * fh).round().max(crate::curve::MIN.1),
        ),
        Op::Blur => host.blur(),
        Op::Clipboard(action) => host.clipboard(*action),
        Op::Theme(i) => {
            let theme = THEMES[i % THEMES.len()];
            host.set_theme(if plain {
                schnellui::testing::fuzz::strip_interactions(theme)
            } else {
                theme
            });
        }
        Op::Wait(ms) => host.advance(Duration::from_millis(u64::from(*ms))),
        Op::Burst(on) => host.set_batching(*on),
        Op::Frame => host.frame(),
        Op::ThemeFade(i, ms) => {
            let theme = THEMES[i % THEMES.len()];
            let theme = if plain {
                schnellui::testing::fuzz::strip_interactions(theme)
            } else {
                theme
            };
            host.transition_theme(theme, Duration::from_millis(u64::from(*ms)));
        }
    }
}

/// Takes the pointer and the fingers away, lets go of both buttons, closes
/// menus and clears focus, so no hover, press or focus decoration should
/// remain.
pub fn quiesce(host: &mut HeadlessHost) {
    host.set_batching(false);
    host.window_focus(true);
    for finger in (0..3).chain([GESTURE_FINGER]) {
        host.touch(TouchPhase::Cancel, finger, Point { x: 0.0, y: 0.0 });
    }
    host.release(PointerButton::Left);
    host.release(PointerButton::Right);
    host.pointer_leave();
    // An unfinished composition is the input method's, not the app's: end it
    // as a person who gives up on it does.
    host.ime(schnellui::RawImeEvent::Preedit {
        text: String::new(),
        cursor: None,
    });
    host.key(&HostKey::Escape, false, false);
    host.app_mut().dismiss_context_menu();
    host.blur();
    finish_animations(host);
}

/// Advances virtual time a display frame at a time until every animation
/// has ended (at most ten seconds).
pub fn finish_animations(host: &mut HeadlessHost) {
    host.run_animations(Duration::from_millis(16), Duration::from_secs(10), |_| {});
}
