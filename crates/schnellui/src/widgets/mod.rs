//! # schnellui::widgets
//!
//! The content-primitive **typed builder chain** (SOUL §3.3, §8.1) — the macro's
//! codegen target, frozen thoughtfully because `view!` expands to exactly these
//! calls: `Column::new().child(Text::new("…"))`, `Button::new(label).on_click(…)`,
//! `Text::dynamic(move || …)` for signal-bound slots.
//!
//! Widgets answer *what* is on screen (SOUL §8.1): they draw pixels, **always**
//! carry an AccessKit role + name/value/state/actions, and handle content input.
//! Layout (*where*/*how big*) is a separate crate; a widget only *measures* itself
//! and hands an intrinsic size up. Every builder resolves to a
//! [`WidgetId`](schnellui::scene::WidgetId) in the retained scene when `build`-t.
//!
//! ## The widget-interaction registry (SOUL §3.3, §6.3)
//!
//! The frozen [`View::build`] signature and [`BuildCtx`] give no channel to hand a
//! widget's **content-input handlers** and **dynamic render-effect slots** back to
//! the caller, yet both must be *retained* to fire pointer/action input (§6.3) and
//! to update signal-bound text in place (§3.3). They cannot live in the
//! [`Scene`](schnellui::scene::Scene) (it owns only render-ready ECS columns) nor in
//! the reactive arena (its compute cells are `Send`; widget closures are not). So
//! each SchnellUI `App` owns a [`Runtime`]: `build` populates its currently active
//! runtime,
//! [`dispatch_click`]/[`run_dynamic_slots`] drain it. Because every closure it holds
//! is `!Send`, it can never be part of the `Send` *rendering* path — so it does
//! **not** foreclose the multithreaded rendering Directive #7 protects (that rule
//! bans a `!Send`-forcing *signal* store; the render-ready scene stays `Send`).
//!
//! Dynamic widget producers are tracked by a per-runtime signal subscription
//! group. [`run_dynamic_slots`] drains only the resulting ready widget ids;
//! producer closures remain app-owned and `!Send`, never inside the signal
//! arena. The public surface ([`run_dynamic_slots`], [`dispatch_click`], [`dispatch_focus`],
//! [`dispatch_edit_key`], [`hit_test`], [`cursor_at`], [`reset`]) is what the umbrella's
//! `App::frame`/`dispatch_action` and the windowed event loop wire (SOUL §6.3).

mod basic;
pub use basic::*;
mod context_menu;
pub use context_menu::*;
mod attributes;
pub use attributes::*;
pub mod hot_reload;
pub use hot_reload::*;
mod context;
pub use context::Context;
mod dialog;
pub use dialog::*;
mod spotlight;
pub use spotlight::*;
mod form;
pub use form::*;
mod grouped_tabs;
pub use grouped_tabs::*;
mod panel;
pub use panel::*;
mod list_row;
pub use list_row::*;
mod selection;
pub use selection::*;
mod svg;
pub use svg::*;
mod table;
pub use table::*;
mod template;
pub use template::SceneTemplate;
mod terminal_grid;
pub use terminal_grid::*;
mod rich;
pub use rich::*;
mod text_area;
pub use text_area::*;
mod text_edit;
pub use text_edit::*;
mod uncontrolled;
pub use uncontrolled::{control_changed_by_user, inherit_control_value};
pub(crate) use uncontrolled::{note_authored, text_bits};
mod theme;
#[cfg(any(feature = "render-html", feature = "render-android"))]
pub(crate) use theme::dims_with_black;
pub use theme::*;
mod virtual_list;
pub use virtual_list::*;

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub use schnellui::a11y::SortDirection;
use schnellui::a11y::{ActionFlags, Role, StateFlags};
use schnellui::layout::{Container, ContainerStyle, EdgeInsets, FlexChild, LayoutEngine};
use schnellui::scene::{
    Color, DirtyFlags, PaintData, Point, Primitive, Rect, Scene, Size, TexelRect, WidgetId,
    WidgetKind,
};
use schnellui::text::{FontFace, GlyphAtlas, ShapeOptions, ShapedText, TextShaper};
use slotmap::SecondaryMap;
use smallvec::SmallVec;

/// Re-exported so `Text::wrap`/`Text::align` callers name the modes without a
/// direct `schnellui::text` dependency (SOUL §8.1).
pub use schnellui::text::{TextAlign, WrapMode};

pub use schnellui::layout::{em, px, Length, ResponsiveQuery, ResponsiveTarget};
/// Re-exported so container `justify`/`align` callers — and the `view!` macro's
/// keyword lowering (`row(justify = space_between)`) — name the flex enums without
/// a direct `schnellui::layout` dependency (SOUL §8.1).
pub use schnellui::layout::{Align, Justify};
pub use schnellui::scene::ComponentRef;

#[path = "lib/paint.rs"]
mod paint;
pub(crate) use paint::*;
pub use paint::{emit_text_paint, node_rect, rasterize_and_push, rasterize_lines_and_push};
#[path = "lib/frame.rs"]
mod frame;
pub use frame::*;
#[path = "lib/scroll.rs"]
mod scroll;
pub use scroll::*;
#[path = "lib/touch_scroll.rs"]
mod touch_scroll;
pub use touch_scroll::touch_fling_active;
pub(crate) use touch_scroll::*;
#[path = "lib/interaction.rs"]
mod interaction;
pub use interaction::*;
#[path = "lib/drag.rs"]
mod drag;
pub use drag::*;
#[path = "lib/layout.rs"]
mod layout;
pub use layout::*;
#[path = "lib/text.rs"]
mod text;
pub use text::*;
#[path = "lib/controls.rs"]
mod controls;
pub use controls::*;
#[path = "lib/media.rs"]
mod media;
use media::DynamicImageState;
pub use media::*;
#[path = "lib/reactivity.rs"]
mod reactivity;
use reactivity::RetainedReactivity;
#[cfg(any(test, feature = "fuzzing"))]
#[cfg_attr(not(feature = "fuzzing"), allow(dead_code))]
#[path = "lib/probes.rs"]
pub(crate) mod probes;
#[cfg(test)]
#[path = "lib/tests/mod.rs"]
mod tests;

/// Window-system-independent pointer cursor requested by the widget under the
/// pointer. Windowed hosts translate this semantic set to their native cursor
/// API; headless callers can inspect it in interaction tests. The variants
/// mirror CSS/native cursor names so embedded surfaces can preserve their cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorIcon {
    /// Hide the cursor while it is over the requesting surface.
    None,
    /// The platform's ordinary arrow cursor.
    #[default]
    Default,
    ContextMenu,
    Help,
    /// An enabled control that activates when pressed.
    Pointer,
    Progress,
    Wait,
    Cell,
    Crosshair,
    /// Editable text.
    Text,
    VerticalText,
    Alias,
    Copy,
    Move,
    NoDrop,
    NotAllowed,
    /// Movable dialog chrome before capture.
    Grab,
    /// Movable dialog chrome while captured.
    Grabbing,
    EResize,
    NResize,
    NeResize,
    NwResize,
    SResize,
    SeResize,
    SwResize,
    WResize,
    /// A bottom-right dialog resize handle.
    NwseResize,
    /// A horizontal value control such as a slider.
    EwResize,
    NsResize,
    NeswResize,
    ColResize,
    RowResize,
    AllScroll,
    ZoomIn,
    ZoomOut,
}

/// The shared build context threaded through the tree (SOUL §8.1). Holds the ECS
/// scene plus the layout + text engines and the shared glyph atlas, so a widget can
/// register its geometry, shape+rasterize its text into real glyph quads, and
/// register its intrinsic-size measure while it inserts its node.
pub struct BuildCtx<'a> {
    /// Application dependencies for this subtree. Child modules may explicitly
    /// derive and pass an inline scope without affecting siblings.
    pub context: Context,
    /// Retained non-rendering behavior owned by the application being built.
    pub runtime: Runtime,
    pub scene: &'a mut Scene,
    pub layout: &'a mut LayoutEngine,
    /// Pooled shaper (SOUL §8.1) — text is shaped through it at build + paint-dirty.
    pub text: &'a mut TextShaper,
    /// Shared R8 glyph atlas (SOUL §8.1, §3.2) — needed glyphs are rasterized here.
    pub atlas: &'a mut GlyphAtlas,
    /// Logical→physical scale factor (SOUL §7.1 `--scale`). Text is shaped and
    /// rasterized at `size_px * scale` for crisp physical pixels; positions stay
    /// logical (the renderer re-applies `scale` at draw). `1.0` for standard shots.
    pub scale: f32,
}

/// Everything the builder chain produces implements `View` (SOUL §3.3). Object-safe
/// (boxed `self`) so containers can hold heterogeneous children.
pub trait View: 'static {
    /// Inserts this view's node(s) into the scene under `parent`, wiring any
    /// dynamic slots to `create_effect`s (SOUL §3.3), and returns the root id.
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId;

    /// Tracks a retained property without adding a scene node.
    fn reactive_attr<T: Into<AttributeValue> + 'static>(
        self,
        attribute: Attribute,
        producer: impl FnMut() -> T + 'static,
    ) -> ReactiveAttr
    where
        Self: Sized,
    {
        ReactiveAttr::new(self, producer, attribute)
    }

    /// Sets a minimum outer width on any component without adding a scene node.
    ///
    /// The returned [`Flex`] wrapper registers the constraint directly on this
    /// view's root node, so it works for content leaves and containers alike.
    fn min_width(self, width: f32) -> Flex
    where
        Self: Sized,
    {
        Flex::new().min_width(width).child(self)
    }

    /// Sets a minimum outer height on any component without adding a scene node.
    fn min_height(self, height: f32) -> Flex
    where
        Self: Sized,
    {
        Flex::new().min_height(height).child(self)
    }

    /// Shows this component only while `query` matches the live viewport or its
    /// immediate parent container. The wrapper inserts no scene node.
    ///
    /// ```
    /// # use schnellui::widgets::{em, Button, ResponsiveQuery, View as _};
    /// let desktop_action = Button::new("Export").show_when(
    ///     ResponsiveQuery::viewport().min_width(em(48.0))
    /// );
    /// ```
    fn show_when(self, query: ResponsiveQuery) -> Responsive
    where
        Self: Sized,
    {
        Responsive::new(query).child(self)
    }

    /// Attaches a stable application-created reference to this component without
    /// inserting a scene node.
    fn with_ref(self, reference: ComponentRef) -> Referenced
    where
        Self: Sized,
    {
        Referenced::new(reference).child(self)
    }

    /// Keeps this component and everything in it out of every spotlight's dim:
    /// it is not dimmed and takes the pointer first while a dim covers the
    /// page. Use it for a step-by-step dialog or a control a tutorial must
    /// leave working. The wrapper inserts no scene node and the component
    /// keeps its layout slot, scroll clipping, tab order and accessibility.
    ///
    /// Popups and dialogs the component opens are overlays of their own and
    /// are still dimmed. For a dialog, prefer [`Dialog::above_spotlight`].
    fn above_spotlight(self) -> AboveSpotlight
    where
        Self: Sized,
    {
        AboveSpotlight::new().child(self)
    }
}

/// A type-erased child in a container (SOUL §3.3).
pub type AnyView = Box<dyn View>;

/// A content-input handler — the identical closure a pointer *and* an inbound
/// AccessKit `ActionRequest` fire (SOUL §6.3).
pub type ClickHandler = Box<dyn FnMut() + 'static>;

/// A content-input handler for editable text widgets.
type InputHandler = Box<dyn FnMut(&str) + 'static>;

/// A signal-bound text producer for a dynamic slot (`Text::dynamic_into`, SOUL §3.3).
/// It appends the current text to a cleared, reused buffer, so a changed slot
/// costs no producer `String` once the buffer has warmed up.
pub type TextFn = Box<dyn FnMut(&mut String) + 'static>;

/// A signal-bound value producer for numeric widgets.
pub type ValueFn<T> = Box<dyn FnMut() -> T + 'static>;

/// Result of releasing a pointer that may have started on a drag source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragRelease {
    /// No drag source owned the press.
    None,
    /// The pointer never crossed the drag threshold; activate this widget as a
    /// normal click.
    Click(WidgetId),
    /// A real drag ended. `accepted` reports whether it landed on a drop target.
    Drop { accepted: bool },
}

/// Read-only snapshot of pointer captures owned by the widget runtime.
///
/// Native hosts use this to diagnose interaction streams without exposing the
/// widget runtime's private drag and dialog implementation details.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InteractionDebugState {
    /// Widget that owns a possible or active content drag.
    pub content_drag_source: Option<WidgetId>,
    /// Whether that content drag has crossed the activation threshold.
    pub content_drag_active: bool,
    /// Whether dialog chrome currently owns the pointer for move/resize.
    pub dialog_pointer_capture: bool,
}

/// Spatial result of dropping inside a [`DockArea`]. The center means "join this
/// pane"; edge positions mean "split the pane on this side".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockPosition {
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

impl DockPosition {
    pub const ALL: [DockPosition; 5] = [
        DockPosition::Center,
        DockPosition::Left,
        DockPosition::Right,
        DockPosition::Top,
        DockPosition::Bottom,
    ];

    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DropHover {
    target: WidgetId,
    preview: WidgetId,
    position: DockPosition,
    reorder: Option<TabReorderHover>,
    /// The pointer is over the dock target's tab bar, labels or the empty strip:
    /// a join, previewed as the bar band instead of the whole pane.
    over_bar: bool,
    /// Number of preview primitives appended to `target` and removed on leave.
    preview_prims: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TabReorderHover {
    bar: WidgetId,
    from: usize,
    to: usize,
    /// The dragged tab lands after the hovered one, else before it: the
    /// insertion bar sits on that edge.
    after: bool,
}

#[derive(Clone, Copy, Debug)]
struct DragPointerCapture {
    source: WidgetId,
    origin: Point,
    /// Where the pointer was last reported, so a rebuilt tree can find the
    /// drop target under it again.
    last: Point,
    active: bool,
    hovered: Option<DropHover>,
}

struct ScrollState {
    scrollbar: bool,
    /// Colour and height of the fade at an edge with more content beyond it.
    edge_fade: Option<(Color, f32)>,
    edge_auto_scroll: bool,
    follow_end: bool,
    restoration_key: Option<Cow<'static, str>>,
    debounced: Option<DebouncedScroll>,
}

/// Trailing-edge scroll notification retained by its viewport. Keeping it beside
/// the viewport state makes detached scroll nodes cancel naturally when their
/// runtime record is purged.
struct DebouncedScroll {
    delay: Duration,
    max_wait: Duration,
    /// Taken before user code runs, then restored if the viewport still exists.
    /// `Option` avoids allocating a dummy callback at every due deadline.
    callback: Option<Box<dyn FnMut(f32) + 'static>>,
    burst_start: Option<Instant>,
    deadline: Option<Instant>,
    latest_offset: f32,
}

#[derive(Clone, Copy, Debug)]
struct ScrollbarPointerCapture {
    id: WidgetId,
    /// Pointer distance from the thumb's leading edge at capture time.
    grab_offset: f32,
}

#[derive(Clone, Copy, Debug)]
struct EdgeAutoScrollState {
    id: WidgetId,
    direction: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TabReorderItem {
    bar: WidgetId,
    index: usize,
}

type TabReorderHandler = Box<dyn FnMut(usize, usize) + 'static>;

// ---------------------------------------------------------------------------
// visual + metric constants (deterministic for shots, SOUL §7.3)
// ---------------------------------------------------------------------------

/// Fallback line-box height as a fraction of the em — used only to reserve a
/// sensible box height for an *empty* editable field (real text takes its height
/// from the shaper, SOUL §8.1).
const EMPTY_LINE_RATIO: f32 = 1.2;
/// Button horizontal padding (each side).
const PAD_H: f32 = 8.0;
/// Button vertical padding (each side).
const PAD_V: f32 = 6.0;
/// Label font size for buttons.
const BUTTON_TEXT_SIZE: f32 = 16.0;
/// Checkbox edge length.
const CHECKBOX_SIZE: f32 = 18.0;
/// Native vertical scrollbar geometry, in logical pixels.
const SCROLLBAR_WIDTH: f32 = 10.0;
const SCROLLBAR_INSET: f32 = 2.0;
// Layout reserves exactly the strip the bar paints in.
const _: () = assert!(SCROLLBAR_WIDTH + SCROLLBAR_INSET == crate::layout::SCROLLBAR_GUTTER);
const SCROLLBAR_MIN_THUMB: f32 = 20.0;
/// Pointer-edge scrolling uses a deliberately small, stable activation strip.
const EDGE_AUTO_SCROLL_ZONE: f32 = 24.0;
const EDGE_AUTO_SCROLL_STEP: f32 = 12.0;

// Colours live in the app runtime's design system (SOUL §8.1): widgets read
// [`theme`] tokens at build/dispatch — no colour constants remain here.

// ---------------------------------------------------------------------------
// intrinsic text measurement + glyph emission (SOUL §8.1, §3.2)
// ---------------------------------------------------------------------------

/// Normalizes a scale factor to a strictly-positive value (defends against a `0`
/// or negative `--scale` divide-by-zero — SOUL §7.1).
#[inline]
fn norm_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// The integer physical pixel size a `size_px` logical run is rasterized at under
/// `scale` (SOUL §7.1 `--scale`). Glyphs are shaped/rasterized at physical pixels
/// for crispness; the atlas key carries this size so distinct scales are distinct
/// atlas entries (SOUL §8.1).
#[inline]
fn phys_size_px(size_px: f32, scale: f32) -> f32 {
    (size_px * norm_scale(scale)).round().max(1.0)
}

/// The rect a node paints into: its computed [`LayoutBox`](schnellui::scene::LayoutBox)
/// rect once layout has run, else a provisional origin box of its intrinsic size
/// (mount happens before the first layout pass — SOUL §8.1 pass order).
///
/// Public so external widget crates (e.g. `schnellui::charts`) resolve their own paint
/// rect the same way the built-in leaves do, instead of re-deriving the layout/mount
/// fallback rule.
const TOOLTIP_GAP: f32 = 8.0;
const TOOLTIP_PAD_X: f32 = 8.0;
const TOOLTIP_PAD_Y: f32 = 5.0;
const TOOLTIP_VIEWPORT_MARGIN: f32 = 4.0;
/// The widest a tooltip's text runs before it wraps, in logical pixels: the
/// whole of a long label cut short stays readable inside the window.
const TOOLTIP_MAX_TEXT_WIDTH: f32 = 400.0;

/// Where a hover tooltip sits against its control. A side that has no room in
/// the window flips to the opposite side, and `Before` and `After` fall back
/// to [`TooltipSide::Above`] when neither has room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TooltipSide {
    /// Above the control, or below it when the top of the window is close.
    #[default]
    Above,
    /// Below the control, or above it when the bottom of the window is close.
    /// For a control whose neighbour above is another control or a heading.
    Below,
    /// Left of the control, level with it. For small controls in a row of a
    /// list, whose neighbours above and below are other rows.
    Before,
    /// Right of the control, level with it. For a column of icons along the
    /// window's left edge, where above would cover the icon before it.
    After,
    /// Inside the control, centred on its bottom edge and `gap` up from it. For
    /// a large control such as a video tile in a grid, whose every neighbour is
    /// another tile a tooltip outside would cover.
    Inside,
}

/// One [`HoverWithin`]: whether the pointer was inside at the last pointer
/// update, and who to tell when that changes.
struct HoverWithinState {
    inside: bool,
    /// Taken out while it runs, so no registry borrow is held across user code.
    on_change: Option<Box<dyn FnMut(bool) + 'static>>,
}

/// One [`FocusWithin`]: whether keyboard focus was inside at the last focus
/// change, and who to tell when that changes.
struct FocusWithinState {
    inside: bool,
    /// Taken out while it runs, so no registry borrow is held across user code.
    on_change: Option<Box<dyn FnMut(bool) + 'static>>,
}

#[derive(Clone, Copy)]
struct HoverTooltipState {
    base_primitive_end: usize,
    background: usize,
    glyph_start: usize,
    glyph_end: usize,
    size: Size,
    background_color: Color,
    text_color: Color,
    visible: bool,
    side: TooltipSide,
    /// Extra distance between the control and the tooltip, on top of the
    /// usual gap. See [`set_tooltip_gap`].
    extra_gap: f32,
    /// Primitives in the host's own paint (before `base_primitive_end`) that show
    /// only with the tooltip, each with its shown colour: a chart tints the
    /// hovered mark this way. See [`set_tooltip_highlights`].
    highlights: [Option<(usize, Color)>; 2],
    /// Shows while the host wears the keyboard focus ring too, not only under
    /// the pointer: the whole of a label cut with an ellipsis. See
    /// [`set_tooltip_on_focus`].
    on_focus: bool,
    /// The node that holds the tooltip's primitives when they are not in the
    /// host's own paint. See [`register_floating_tooltip`].
    node: Option<WidgetId>,
}

/// Makes primitives `indices` of `id`'s own paint show only while its hover
/// tooltip shows, in the given colours. They should be built transparent. Call
/// after [`register_hover_tooltip`]; a host without a tooltip is left alone.
pub(crate) fn set_tooltip_highlights(
    runtime: &Runtime,
    id: WidgetId,
    highlights: [Option<(usize, Color)>; 2],
) {
    runtime.with(|registry| {
        if let Some(tooltip) = registry.borrow_mut().hover_tooltips.get_mut(id) {
            tooltip.highlights = highlights;
        }
    });
}

/// Records the host window's logical size, which bounds where hover tooltips
/// go. The next [`reposition_paint`] re-places every tooltip when it changed.
pub fn set_window_size(runtime: &Runtime, size: Size) {
    runtime.with(|registry| {
        let mut registry = registry.borrow_mut();
        if registry.window != Some(size) {
            registry.window = Some(size);
            registry.window_resized = true;
        }
    });
}

/// Takes the "window changed size" flag that [`set_window_size`] raised.
pub(crate) fn take_window_resized(runtime: &Runtime) -> bool {
    runtime.with(|registry| std::mem::take(&mut registry.borrow_mut().window_resized))
}

/// Makes the hover tooltips on `root` and its descendants sit to the left of
/// their control, level with it, when there is room. For small controls in a
/// row of a list, whose neighbours above and below are other rows.
pub(crate) fn place_tooltips_beside(runtime: &Runtime, scene: &Scene, root: WidgetId) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        set_tooltip_side(runtime, id, TooltipSide::Before);
        if let Some(node) = scene.node(id) {
            stack.extend(node.children.iter().copied());
        }
    }
}

/// Sets the side the hover tooltip of `id` sits on. Call after
/// [`register_hover_tooltip`]; a host without a tooltip is left alone.
pub(crate) fn set_tooltip_side(runtime: &Runtime, id: WidgetId, side: TooltipSide) {
    runtime.with(|registry| {
        if let Some(tooltip) = registry.borrow_mut().hover_tooltips.get_mut(id) {
            tooltip.side = side;
        }
    });
}

/// Sets how much further than the usual gap the hover tooltip of `id` sits
/// from its control. Call after [`register_hover_tooltip`]; a host without a
/// tooltip is left alone.
pub(crate) fn set_tooltip_gap(runtime: &Runtime, id: WidgetId, extra: f32) {
    runtime.with(|registry| {
        if let Some(tooltip) = registry.borrow_mut().hover_tooltips.get_mut(id) {
            tooltip.extra_gap = extra.max(0.0);
        }
    });
}

fn hover_tooltip_origin(
    target: Rect,
    tooltip: Size,
    viewport: Rect,
    side: TooltipSide,
    extra_gap: f32,
) -> Point {
    let gap = TOOLTIP_GAP + extra_gap;
    let before = target.x - gap - tooltip.width;
    let after = target.right() + gap;
    // The side asked for first, then the opposite one.
    let beside = match side {
        TooltipSide::Above | TooltipSide::Below | TooltipSide::Inside => [None, None],
        TooltipSide::Before => [Some(before), Some(after)],
        TooltipSide::After => [Some(after), Some(before)],
    };
    for x in beside.into_iter().flatten() {
        let top = viewport.y + TOOLTIP_VIEWPORT_MARGIN;
        let bottom = (viewport.bottom() - TOOLTIP_VIEWPORT_MARGIN - tooltip.height).max(top);
        if x >= viewport.x + TOOLTIP_VIEWPORT_MARGIN
            && x + tooltip.width <= viewport.right() - TOOLTIP_VIEWPORT_MARGIN
        {
            let y = (target.y + (target.height - tooltip.height) * 0.5).clamp(top, bottom);
            return Point { x, y };
        }
    }
    let left = viewport.x + TOOLTIP_VIEWPORT_MARGIN;
    let right = (viewport.right() - TOOLTIP_VIEWPORT_MARGIN - tooltip.width).max(left);
    // Centred on the target, so it reads as the target's name; a target near
    // a window edge pushes it inward.
    let x = (target.x + (target.width - tooltip.width) * 0.5).clamp(left, right);

    let top = viewport.y + TOOLTIP_VIEWPORT_MARGIN;
    let bottom = viewport.bottom() - TOOLTIP_VIEWPORT_MARGIN;
    if side == TooltipSide::Inside {
        // Over the control's foot, never above its top, and kept in the window.
        let y = (target.bottom() - gap - tooltip.height)
            .max(target.y)
            .clamp(top, (bottom - tooltip.height).max(top));
        return Point { x, y };
    }
    let above = target.y - gap - tooltip.height;
    let below = target.bottom() + gap;
    let above_fits = above >= top;
    let below_fits = below + tooltip.height <= bottom;
    let prefer_below = side == TooltipSide::Below;
    let y = if below_fits && (prefer_below || !above_fits) {
        below
    } else {
        above
    };
    // A target past the window's edge (a row the window cut off) leaves no
    // side that fits; the tooltip still stays in the window.
    let y = y.clamp(top, (bottom - tooltip.height).max(top));

    Point { x, y }
}

/// Repositions only the tooltip tail of a node's paint after final layout is
/// known. The preferred placement is above the target, aligned with its edge
/// nearer the window's middle; edge controls clamp horizontally and flip below
/// when the top edge is tight.
fn position_hover_tooltip(runtime: &Runtime, scene: &mut Scene, id: WidgetId) {
    let (tooltip, window) = runtime.with(|registry| {
        let registry = registry.borrow();
        (registry.hover_tooltips.get(id).copied(), registry.window)
    });
    if let Some(tooltip) = tooltip {
        place_hover_tooltip(scene, id, &tooltip, window);
    }
}

/// [`position_hover_tooltip`] for a caller that already holds the registry.
fn place_hover_tooltip(
    scene: &mut Scene,
    id: WidgetId,
    tooltip: &HoverTooltipState,
    window: Option<Size>,
) {
    let painted = tooltip.node.unwrap_or(id);
    // The window bounds placement when the host has told us its size; the root's
    // box is the fallback, and can be larger than the window.
    let viewport = match window {
        Some(size) => Rect::new(0.0, 0.0, size.width, size.height),
        None => {
            let Some(root) = scene.root() else { return };
            let Some(rect) = scene.layout(root).map(|layout| layout.rect) else {
                return;
            };
            rect
        }
    };
    let Some(target) = scene.layout(id).map(|layout| layout.rect) else {
        return;
    };
    let Some(Primitive::SolidRect { rect, .. }) = scene
        .paint(painted)
        .and_then(|paint| paint.primitives.get(tooltip.background))
    else {
        return;
    };
    // The window bounds apply where the control is drawn, which a scrolled
    // list moves away from its layout box.
    let (offset, _) = scene.composite_context(id);
    let mut drawn = target;
    drawn.x += offset.x;
    drawn.y += offset.y;
    let origin = hover_tooltip_origin(
        drawn,
        tooltip.size,
        viewport,
        tooltip.side,
        tooltip.extra_gap,
    );
    let dx = origin.x - offset.x - rect.x;
    let dy = origin.y - offset.y - rect.y;
    if dx.abs() < 0.001 && dy.abs() < 0.001 {
        return;
    }
    let paint = scene.paint_mut(painted);
    for primitive in &mut paint.primitives[tooltip.background..tooltip.glyph_end] {
        match primitive {
            Primitive::SolidRect { rect, .. }
            | Primitive::StrokeRect { rect, .. }
            | Primitive::GlyphQuad { rect, .. }
            | Primitive::ImageQuad { rect, .. } => {
                rect.x += dx;
                rect.y += dy;
            }
            Primitive::Line { from, to, .. } => {
                from.x += dx;
                from.y += dy;
                to.x += dx;
                to.y += dy;
            }
        }
    }
}

/// Appends a pre-rasterized tooltip fragment in a transparent state. Pointer
/// proximity only recolors these stable primitives, so showing a tooltip needs
/// no shaping, atlas work, or allocation on the interaction path.
// Grouping these into a parameter struct would only move the list around.
#[allow(clippy::too_many_arguments)]
fn emit_hover_tooltip(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    node: Option<WidgetId>,
    label: &str,
    button_size: Size,
    scale: f32,
) -> HoverTooltipState {
    let inv = 1.0 / norm_scale(scale);
    let phys = phys_size_px(TOOLTIP_TEXT_SIZE, scale);
    let mut shaped = runtime.with(|rt| std::mem::take(&mut rt.borrow_mut().tooltip_shaped));
    shaper.shape_into(
        label,
        &ShapeOptions::new(phys)
            .max_width(Some(TOOLTIP_MAX_TEXT_WIDTH * norm_scale(scale)))
            .wrap(WrapMode::Word),
        &mut shaped,
    );
    let text_size = Size {
        width: shaped.width * inv,
        height: shaped.height * inv,
    };
    let tooltip_size = Size {
        width: text_size.width + 2.0 * TOOLTIP_PAD_X,
        height: text_size.height + 2.0 * TOOLTIP_PAD_Y,
    };
    // Right-align above the hit target. This keeps compact actions at a
    // navigation row's trailing edge without spilling the label into adjacent
    // content columns.
    let origin = Point {
        x: button_size.width - tooltip_size.width,
        y: -tooltip_size.height - TOOLTIP_GAP,
    };
    let theme = theme_for(runtime, id);
    let pd = scene.paint_mut(node.unwrap_or(id));
    let base_primitive_end = pd.primitives.len();
    let background = pd.primitives.len();
    pd.primitives.push(Primitive::SolidRect {
        rect: Rect::new(origin.x, origin.y, tooltip_size.width, tooltip_size.height),
        color: Color::TRANSPARENT,
        corner_radius: theme.shape.radius(4.0, tooltip_size.height),
    });
    let glyph_start = pd.primitives.len();
    rasterize_lines_and_push(
        pd,
        shaper,
        atlas,
        &shaped,
        phys as u32,
        Color::TRANSPARENT,
        scale,
        Point {
            x: origin.x + TOOLTIP_PAD_X,
            y: origin.y + TOOLTIP_PAD_Y,
        },
    );
    let glyph_end = pd.primitives.len();
    runtime.with(|rt| rt.borrow_mut().tooltip_shaped = shaped);
    HoverTooltipState {
        base_primitive_end,
        background,
        glyph_start,
        glyph_end,
        size: tooltip_size,
        background_color: theme.text,
        text_color: tooltip_ink(&theme),
        visible: false,
        side: TooltipSide::Above,
        extra_gap: 0.0,
        highlights: [None; 2],
        on_focus: false,
        node,
    }
}

/// The text color of a tooltip, whose fill is the theme's text color: the
/// surface while it reads at 7:1 on it and is the darker of the two, else
/// black or white. A muted theme (a status bar's) has a mid-tone text color
/// the surface falls short on, and a dark theme's surface is a tinted grey
/// that reads weaker on the pale fill than black does.
fn tooltip_ink(theme: &Theme) -> Color {
    use crate::widgets::theme::{contrast_ratio, luminance};
    if contrast_ratio(theme.surface, theme.text) >= 7.0
        && luminance(theme.surface) > luminance(theme.text)
    {
        theme.surface
    } else {
        theme.ink_on(theme.text)
    }
}

/// Pre-rasterizes and registers hover text for a widget. Buttons opt into this
/// with [`Button::tooltip`]; meaningful raster and vector images register their
/// [`Image::alt`] / [`Svg::alt`](crate::widgets::Svg::alt) text automatically.
const TOOLTIP_OVERLAY_LEVEL: u8 = 5;

/// Dropdown and combobox lists and context menus. Someone is choosing from
/// one right now, so it opens above every dialog, modal ones included.
pub(crate) const POPUP_OVERLAY_LEVEL: u8 = 30;

// Grouping these into a parameter struct would only move the list around.
#[allow(clippy::too_many_arguments)]
pub(crate) fn register_hover_tooltip(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    label: &str,
    target_size: Size,
    scale: f32,
) {
    register_tooltip_on(
        runtime,
        scene,
        shaper,
        atlas,
        id,
        None,
        label,
        target_size,
        scale,
    );
}

/// [`register_hover_tooltip`] for a host that must not be painted as an overlay,
/// such as a list row with controls laid over it. The tooltip gets a node of its
/// own under the host: an overlay that is hidden until the tooltip shows, so it
/// lies over sibling panels and outside the scroll viewport while the host stays
/// in its place. The node has no layout box, so it takes no room and no press.
// Grouping these into a parameter struct would only move the list around.
#[allow(clippy::too_many_arguments)]
pub(crate) fn register_floating_tooltip(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    label: &str,
    target_size: Size,
    scale: f32,
) {
    if label.is_empty() {
        return;
    }
    let node = scene.insert(WidgetKind::Column, Some(id));
    scene.set_placed_by_hand(node);
    elevate_tooltip_host(scene, node);
    scene.set_visible(node, false);
    runtime.with(|registry| registry.borrow_mut().tooltip_nodes.insert(node, ()));
    register_tooltip_on(
        runtime,
        scene,
        shaper,
        atlas,
        id,
        Some(node),
        label,
        target_size,
        scale,
    );
}

// Grouping these into a parameter struct would only move the list around.
#[allow(clippy::too_many_arguments)]
fn register_tooltip_on(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    id: WidgetId,
    node: Option<WidgetId>,
    label: &str,
    target_size: Size,
    scale: f32,
) {
    if label.is_empty() {
        return;
    }
    let tooltip = emit_hover_tooltip(
        runtime,
        scene,
        shaper,
        atlas,
        id,
        node,
        label,
        target_size,
        scale,
    );
    runtime.with(|registry| {
        let mut registry = registry.borrow_mut();
        // A host that registers again, such as a cut label laid out anew,
        // reuses its label's buffer.
        match registry.tooltip_labels.get_mut(id) {
            Some(current) => {
                current.clear();
                current.push_str(label);
            }
            None => {
                registry.tooltip_labels.insert(id, label.to_owned());
            }
        }
        if registry.hover_tooltips.insert(id, tooltip).is_none() {
            registry.tooltip_ids.push(id);
        }
    });
}

/// Makes the hover tooltip of `id` show while `id` wears the keyboard focus
/// ring too. Call after [`register_hover_tooltip`]; a host without a tooltip
/// is left alone.
pub(crate) fn set_tooltip_on_focus(runtime: &Runtime, id: WidgetId) {
    runtime.with(|registry| {
        if let Some(tooltip) = registry.borrow_mut().hover_tooltips.get_mut(id) {
            tooltip.on_focus = true;
        }
    });
}

/// Forgets the hover tooltip of `id`, for a host that cleared its paint and
/// with it the tooltip's primitives. Returns whether it had one.
pub(crate) fn forget_hover_tooltip(runtime: &Runtime, id: WidgetId) -> bool {
    runtime.with(|registry| {
        let mut registry = registry.borrow_mut();
        if registry.hover_tooltips.remove(id).is_none() {
            return false;
        }
        // The label's buffer stays for the next tooltip of `id`.
        registry.tooltip_ids.retain(|tooltip| *tooltip != id);
        true
    })
}

/// Limits the hover tooltip of `id` to the times the window size satisfies `query`.
/// Only a viewport query counts: another target leaves the tooltip as it is.
pub(crate) fn set_tooltip_when(runtime: &Runtime, id: WidgetId, query: ResponsiveQuery) {
    if query.target != ResponsiveTarget::Viewport {
        return;
    }
    runtime.with(|registry| {
        registry.borrow_mut().tooltip_when.insert(id, query);
    });
}

/// Paints a control that carries a hover tooltip as an overlay. Its tooltip
/// extends beyond the control's layout box and must remain visible when the
/// control sits at a panel edge (e.g. the settings sidebar's trailing edge
/// next to a second sidebar). Painting the host widget as an overlay keeps
/// the pre-rasterized tooltip tail above sibling panels without a separate
/// tooltip layer or per-frame allocation.
///
/// Only small controls opt in: an image elevated this way would paint over
/// the content laid out on top of it, such as text over a backdrop picture.
pub(crate) fn elevate_tooltip_host(scene: &mut Scene, id: WidgetId) {
    scene.set_overlay_level(id, TOOLTIP_OVERLAY_LEVEL);
    // Only the tooltip tail floats free of a window's frame clip; the control
    // itself stays clipped to it.
    scene.set_overlay_tail(id);
}

/// The largest media, on either axis, whose alt-text tooltip host is painted
/// as an overlay. An icon-sized image behaves like a control; a larger one is
/// content that other widgets may sit on.
const TOOLTIP_HOST_MEDIA_MAX: f32 = 96.0;

/// [`elevate_tooltip_host`] for an image or vector graphic of `size`.
pub(crate) fn elevate_media_tooltip_host(scene: &mut Scene, id: WidgetId, size: Size) {
    if size.width <= TOOLTIP_HOST_MEDIA_MAX && size.height <= TOOLTIP_HOST_MEDIA_MAX {
        elevate_tooltip_host(scene, id);
    }
}

/// A checkbox's intrinsic box under the ambient shape tokens: the classic edge
/// scaled by density, grown by the ink frame (SOUL §8.1).
fn checkbox_intrinsic(runtime: &Runtime, id: WidgetId) -> Size {
    let sh = theme_for(runtime, id).shape;
    let edge = sh.pad(CHECKBOX_SIZE) + 2.0 * sh.frame;
    Size {
        width: edge,
        height: edge,
    }
}

/// Emits a checkbox's paint: optional ink frame, box surface + check mark when
/// checked (SOUL §8.1). All geometry derives from the laid-out rect, so the
/// density-scaled box keeps its proportions.
fn emit_checkbox_paint(runtime: &Runtime, scene: &mut Scene, id: WidgetId, checked: bool) {
    let rect = node_rect(scene, id, checkbox_intrinsic(runtime, id));
    let t = theme_for(runtime, id);
    let sh = t.shape;
    // Square-ish in every design: a pill-shaped box would read as a radio.
    let radius = sh.radius(4.0, rect.height).min(rect.height * 0.25);
    // An unchecked box is an outlined well; a checked one fills with the
    // accent and carries a check mark, like the switch and radio beside it.
    let frame = sh.frame.max(CHECKBOX_BORDER);
    let invalid = scene
        .a11y(id)
        .is_some_and(|a| StateFlags(a.state).contains(StateFlags::INVALID));
    let edge = if invalid {
        t.invalid_color()
    } else if checked && sh.frame == 0.0 {
        t.accent
    } else {
        t.outline
    };
    let pd = scene.paint_mut(id);
    pd.primitives.clear();
    pd.primitives.push(Primitive::SolidRect {
        rect,
        color: edge,
        corner_radius: radius,
    });
    let inner = Rect::new(
        rect.x + frame,
        rect.y + frame,
        (rect.width - 2.0 * frame).max(0.0),
        (rect.height - 2.0 * frame).max(0.0),
    );
    pd.primitives.push(Primitive::SolidRect {
        rect: inner,
        color: if checked { t.accent } else { t.surface },
        corner_radius: (radius - frame).max(0.0),
    });
    if checked {
        let at = |fx: f32, fy: f32| Point {
            x: inner.x + inner.width * fx,
            y: inner.y + inner.height * fy,
        };
        let stroke = (rect.height * 0.12).max(1.6);
        let (a, b, c) = (at(0.2, 0.52), at(0.42, 0.74), at(0.8, 0.28));
        for (from, to) in [(a, b), (b, c)] {
            pd.primitives.push(Primitive::Line {
                from,
                to,
                width: stroke,
                color: t.on_accent,
            });
        }
    }
}

/// Width of an unchecked checkbox's outline in a frameless design.
const CHECKBOX_BORDER: f32 = 1.5;

/// Slider intrinsic track size (SOUL §8.1).
const SLIDER_SIZE: Size = Size {
    width: 120.0,
    height: 20.0,
};

/// A slider's intrinsic track size under the ambient shape tokens: classic
/// width, density-scaled height (SOUL §8.1).
fn slider_intrinsic(runtime: &Runtime, id: WidgetId) -> Size {
    Size {
        width: SLIDER_SIZE.width,
        height: theme_for(runtime, id).shape.pad(SLIDER_SIZE.height),
    }
}

/// Emits a slider's paint: a centered rail, its accent fill, and a tactile thumb.
/// Cleared-and-refilled in place (§4.4); shared by build, keyboard/a11y adjustment,
/// and pointer scrubbing.
fn emit_slider_paint(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    frac: f32,
    disabled: bool,
) {
    let rect = node_rect(scene, id, slider_intrinsic(runtime, id));
    let t = theme_for(runtime, id);
    let thumb = t.shape.pad(16.0).min(rect.height).max(8.0);
    let rail_h = t.shape.pad(6.0).min(rect.height);
    let rail = Rect::new(
        rect.x + thumb * 0.5,
        rect.y + (rect.height - rail_h) * 0.5,
        (rect.width - thumb).max(0.0),
        rail_h,
    );
    let fill_w = rail.width * frac;
    let thumb_x = rail.x + fill_w;
    let radius = t.shape.pill(rail_h);
    let track_color = if disabled {
        t.surface_muted
    } else {
        t.track_color()
    };
    let active_color = if disabled {
        t.disabled
    } else {
        t.indicator_color()
    };
    let pd = scene.paint_mut(id);
    pd.primitives.clear();
    // The rail is inset by half the thumb and the thumb is centred in the box,
    // so the ink's corner is not the box's. Anchor layout moves on the box.
    pd.origin = Some(Point {
        x: rect.x,
        y: rect.y,
    });
    pd.primitives.push(Primitive::SolidRect {
        rect: rail,
        color: track_color,
        corner_radius: radius,
    });
    pd.primitives.push(Primitive::SolidRect {
        rect: Rect::new(rail.x, rail.y, fill_w, rail.height),
        color: active_color,
        corner_radius: radius,
    });
    pd.primitives.push(Primitive::SolidRect {
        rect: Rect::new(
            thumb_x - thumb * 0.5,
            rect.y + (rect.height - thumb) * 0.5,
            thumb,
            thumb,
        ),
        color: active_color,
        corner_radius: t.shape.pill(thumb),
    });
}

/// Paints the slider `id` again at `laid`, its laid-out box, when that box is wider or
/// narrower than the one its paint was made for. A slider that fills its row
/// ([`Slider::fill`]) only learns its width from layout, and a plain slide would keep the
/// classic track while the pointer scrubs across the whole box. Returns whether it painted.
pub(crate) fn resize_slider_paint(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    laid: Rect,
) -> bool {
    if scene.node(id).map(|node| node.kind) != Some(WidgetKind::Slider) {
        return false;
    }
    // A hover, press or focus halo is inserted before the rail: skip the
    // washes, or the halo's width reads as the rail's and a slider that has
    // the right width paints again under its decorations.
    let washes = crate::widgets::decoration_washes(runtime, id);
    let painted = match scene.paint(id) {
        Some(pd) => match (
            pd.origin,
            pd.primitives
                .iter()
                .enumerate()
                .find(|(i, _)| !washes.contains(i))
                .map(|(_, p)| p),
        ) {
            (Some(origin), Some(Primitive::SolidRect { rect, .. })) => {
                // The rail is inset by half the thumb at both ends.
                let inset = rect.x - origin.x;
                rect.width + 2.0 * inset
            }
            _ => return false,
        },
        None => return false,
    };
    if (painted - laid.width).abs() < 0.5 {
        return false;
    }
    let Some((value, min, max)) = runtime.with(|rt| {
        rt.borrow()
            .sliders
            .get(id)
            .map(|state| (state.value, state.min, state.max))
    }) else {
        return false;
    };
    let frac = if max > min {
        ((value - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let disabled = scene
        .a11y(id)
        .is_some_and(|a| StateFlags(a.state).contains(StateFlags::DISABLED));
    // The paint starts over, so decorations on it come off first and go back
    // on the new primitives, or their records point at the wrong ones.
    let lifted = crate::widgets::lift_decorations(runtime, scene, id);
    emit_slider_paint(runtime, scene, id, frac, disabled);
    crate::widgets::restore_decorations(runtime, scene, lifted);
    true
}

/// Emits a solid placeholder box for media leaves (image/icon) (SOUL §8.1).
fn emit_media_paint(runtime: &Runtime, scene: &mut Scene, id: WidgetId, intrinsic: Size) {
    let rect = node_rect(scene, id, intrinsic);
    let t = theme_for(runtime, id);
    let radius = t.shape.radius(4.0, rect.height);
    let pd = scene.paint_mut(id);
    pd.primitives.clear();
    // An image with no pixels yet: a framed well with a small picture glyph
    // (a sun over a ridge), so it reads as "image goes here", not as a gray
    // block of unknown purpose.
    // The well's edge reads at 3:1 like a field's, in the design's frame
    // weight when it has one.
    let frame = t.shape.frame.max(1.0);
    pd.primitives.push(Primitive::SolidRect {
        rect,
        color: if t.shape.frame > 0.0 {
            t.outline
        } else {
            t.track_color()
        },
        corner_radius: radius,
    });
    pd.primitives.push(Primitive::SolidRect {
        rect: Rect::new(
            rect.x + frame,
            rect.y + frame,
            (rect.width - 2.0 * frame).max(0.0),
            (rect.height - 2.0 * frame).max(0.0),
        ),
        // A design whose muted surface is its selection (Brutal's yellow)
        // keeps an empty well on the plain surface.
        color: if t.surface_muted == t.selection {
            t.surface
        } else {
            t.surface_muted
        },
        corner_radius: (radius - frame).max(0.0),
    });
    let edge = rect.width.min(rect.height);
    if edge < 12.0 {
        return;
    }
    let glyph = (edge * 0.5).min(28.0);
    let gx = rect.x + (rect.width - glyph) * 0.5;
    let gy = rect.y + (rect.height - glyph) * 0.5;
    let ink = t.text_muted;
    let stroke = (glyph * 0.08).max(1.2);
    let at = |fx: f32, fy: f32| Point {
        x: gx + glyph * fx,
        y: gy + glyph * fy,
    };
    for (from, to) in [
        (at(0.0, 0.9), at(0.35, 0.5)),
        (at(0.35, 0.5), at(0.6, 0.75)),
        (at(0.6, 0.75), at(0.75, 0.6)),
        (at(0.75, 0.6), at(1.0, 0.9)),
    ] {
        pd.primitives.push(Primitive::Line {
            from,
            to,
            width: stroke,
            color: ink,
        });
    }
    let sun = glyph * 0.2;
    pd.primitives.push(Primitive::SolidRect {
        rect: Rect::new(gx + glyph * 0.68, gy + glyph * 0.1, sun, sun),
        color: ink,
        corner_radius: sun * 0.5,
    });
}

// ---------------------------------------------------------------------------
// the app-owned widget-interaction runtime
// ---------------------------------------------------------------------------

/// Retained content-input handlers for one widget (SOUL §6.3). One inbound path for
/// pointer *and* AccessKit `ActionRequest`.
#[derive(Default)]
pub(crate) struct Handlers {
    click: Option<ClickHandler>,
    /// Fired when a sortable table column header requests a new direction.
    sort: Option<Box<dyn FnMut(SortDirection) + 'static>>,
    toggle: Option<Box<dyn FnMut(bool) + 'static>>,
    change: Option<Box<dyn FnMut(f32) + 'static>>,
    input: Option<InputHandler>,
    /// Fired when Enter is pressed in a focused single-line text input. On a
    /// [`Form`] it is the form's `on_submit`.
    submit: Option<ClickHandler>,
    /// A [`Button::submit`]: activating it submits the nearest enclosing form.
    submits_form: bool,
    /// A [`Radio::arrows_select`]`(false)`: arrows move focus without selecting.
    radio_arrows_focus_only: bool,
    /// A [`Radio::row`]: the height the mark is centred in before layout has run.
    radio_row: Option<f32>,
    /// Pointer-drag lifecycle for dockable/reorderable content. Drag input is
    /// deliberately separate from `click`: a short press still activates the
    /// widget, while crossing the movement threshold starts capture.
    drag_start: Option<ClickHandler>,
    drag_end: Option<Box<dyn FnMut(bool) + 'static>>,
    /// Fired when an active drag is released over this widget.
    drop: Option<ClickHandler>,
    /// Position-aware pane docking. Unlike a small explicit drop control, this
    /// turns the whole area into an implicit center/edge target.
    dock: Option<Box<dyn FnMut(DockPosition) + 'static>>,
    /// Pointer-transparent, last-painted child used for a dock area's preview.
    dock_preview: Option<WidgetId>,
    /// The hidden chip naming each zone, by [`DockPosition::index`].
    dock_labels: [Option<WidgetId>; 5],
    /// Asked while a drag hovers the dock area or drop target, with the zone
    /// under the pointer (`Center` for a plain drop target): false makes it no
    /// target there for this drag, so a drop that would change nothing shows
    /// no preview.
    dock_accepts: Option<Box<dyn Fn(DockPosition) -> bool + 'static>>,
    /// fired with the new vertical offset after a scroll (SOUL §6.3) — the same
    /// handler wheel input and an inbound `ScrollUp`/`ScrollDown` action both reach.
    scroll: Option<Box<dyn FnMut(f32) + 'static>>,
    /// A [`Splitter`]: its drag moves a guide line instead of looking for a
    /// drop target, and the release reports how far.
    splitter: Option<SplitterState>,
    /// A row of a list or a tab's close button: it sits flush with its
    /// neighbours, so its focus ring stays inside its edge, as a tab's or a
    /// list item's does.
    pub(crate) flush_row: bool,
    /// A row that asked for its focus ring outside its edge
    /// ([`crate::widgets::ListRow::focus_outset`]): it stands apart from its
    /// neighbours, so the ring has room there.
    pub(crate) ring_outset: bool,
}

/// One dynamic text slot: a signal-bound producer whose value mutates the retained
/// node in place on change (SOUL §3.3 `RenderEffect`). Readiness and dependency
/// tracking live in the runtime's retained subscription module.
struct DynSlot {
    /// the producer; `take`-n out before running so no registry borrow is held
    /// across user code (mirrors the never-hold-lock-across-user-code rule, §3.1).
    f: Option<TextFn>,
    /// last produced string, for change suppression (§3.1 equality gate).
    last: String,
    /// reused producer output buffer; swapped with `last` on change, so a
    /// changed slot allocates nothing once both buffers have warmed up.
    buf: String,
    /// the last *shaped logical size*, shared with this node's `MeasureFn` so a size
    /// change re-measures (§8.1). Re-shaping owns the metric now (glyph-exact), so
    /// the measure closure just reads this cached size — no heuristic.
    shared: Rc<RefCell<Size>>,
    size_px: f32,
    role: Role,
    /// logical→physical scale captured at build (SOUL §7.1 `--scale`).
    scale: f32,
    /// `true` when this slot's node is a **wrapping/aligned/ellipsis** text leaf
    /// (SOUL §8.1): its paint is owned by [`emit_wrapped_paint`] (a width-aware,
    /// post-layout pass), so on a value change this slot only updates the
    /// [`TextLayout`] text + flags the channels — it never runs the single-line
    /// [`emit_text_paint`]/[`reposition_node`] path.
    wrapped: bool,
}

/// The retained shaping config + text for a **wrapping / aligned / ellipsis** text
/// leaf (SOUL §8.1). Unlike a single-line leaf — whose glyphs are emitted once at
/// build and only *slid* onto their laid-out origin — a wrapped leaf's line breaks
/// (and therefore its glyphs and height) depend on the available width, which is not
/// known until layout runs. So its paint is deferred: the width-aware measure
/// ([`measure_text`]) shapes it during Taffy's measure pass to report a height, and
/// [`emit_wrapped_paint`] re-shapes at the laid-out width to emit the multi-line
/// glyphs. Both share this entry.
struct TextLayout {
    wrap: WrapMode,
    align: TextAlign,
    ellipsis: bool,
    /// shape in the bold face (not applied to an ellipsized text).
    bold: bool,
    size_px: f32,
    scale: f32,
    /// the text to shape; a `Text::dynamic` slot overwrites this on change.
    text: String,
    /// grow-only `(logical avail width → logical size)` measure cache (SOUL §4.4):
    /// a same-width relayout re-shapes nothing. Invalidated (cleared, capacity kept)
    /// when the text changes.
    cache: MeasureCache,
    /// The last shaped glyphs and the logical width they were shaped for. The
    /// measure pass fills it on a cache miss and [`emit_wrapped_paint`] reuses it
    /// when the laid-out width matches, so a measure+paint frame shapes once. Reset
    /// (capacity kept) whenever the text changes.
    shaped: ShapedText,
    shaped_width: Option<f32>,
    /// the node's rect at the last paint emission, so [`emit_wrapped_paint`] re-emits
    /// only when the box actually moved/resized (idempotent, zero-alloc when stable).
    last_emit: Option<Rect>,
    /// text changed since the last emission ⇒ force a re-shape + re-emit.
    dirty: bool,
    /// The ellipsis cut `shaped`: its paint carries a tooltip with the whole text.
    truncated: bool,
    /// Retained Parley layout for width-only reflow without re-shaping.
    parley_cache: Option<Box<crate::text::ShapedLayout>>,
    /// Cached full-line width and cluster cuts for ellipsis truncation.
    ellipsis_cuts: Option<Box<crate::text::EllipsisCuts>>,
}

impl TextLayout {
    /// Shapes `self.text` for a given **logical** available width into
    /// `self.shaped`, honouring the wrap mode / alignment / ellipsis, unless the
    /// result for that width is already there. Shaping happens at physical px
    /// (SOUL §7.1), so the width constraint is scaled up; callers divide the
    /// physical metrics back to logical themselves. An infinite/NaN width means
    /// unconstrained (single line).
    fn shape(&mut self, shaper: &mut TextShaper, avail_w_logical: f32) -> &ShapedText {
        if !self.shape_is_current(avail_w_logical) {
            let phys = phys_size_px(self.size_px, self.scale);
            let sc = norm_scale(self.scale);
            let max_w = if avail_w_logical.is_finite() {
                Some(avail_w_logical.max(0.0) * sc)
            } else {
                None
            };
            #[cfg(test)]
            SHAPE_CALLS.with(|c| c.set(c.get() + 1));
            if self.ellipsis {
                let face = if self.bold {
                    FontFace::SansBold
                } else {
                    FontFace::Sans
                };
                self.truncated = match max_w {
                    Some(mw) => {
                        let cuts = self.ellipsis_cuts.get_or_insert_with(Default::default);
                        shaper.truncate_cached_into(
                            &self.text,
                            phys,
                            mw,
                            face,
                            cuts,
                            &mut self.shaped,
                        )
                    }
                    None => {
                        shaper.shape_into(
                            &self.text,
                            &ShapeOptions::new(phys).face(face),
                            &mut self.shaped,
                        );
                        false
                    }
                };
            } else {
                let mut opts = ShapeOptions::new(phys)
                    .max_width(max_w)
                    .wrap(self.wrap)
                    .align(self.align);
                if self.bold {
                    opts = opts.face(FontFace::SansBold);
                }
                let cache = self.parley_cache.get_or_insert_with(Default::default);
                shaper.shape_cached_into(&self.text, &opts, cache, &mut self.shaped);
            }
            // NaN never equals itself, so an unconstrained width just reshapes.
            self.shaped_width = Some(avail_w_logical);
        }
        &self.shaped
    }

    /// Whether `self.shaped` already is the result for `width` (logical).
    ///
    /// An exact width match always is. A narrower paint width also is when it
    /// still holds the widest line (`shaped_width >= width >= content width`)
    /// for Start-aligned wrapping text or an ellipsis label: greedy line
    /// breaking and truncation choose the same cut points anywhere in that
    /// range, and Start alignment puts no offset on the width. This is the
    /// case for a text leaf in a non-stretch container, where layout hands the
    /// leaf its content width rather than the width it was measured at.
    fn shape_is_current(&self, width: f32) -> bool {
        let Some(shaped_width) = self.shaped_width else {
            return false;
        };
        if shaped_width == width {
            return true;
        }
        if self.align != TextAlign::Start && !self.ellipsis {
            return false;
        }
        let content = self.shaped.width / norm_scale(self.scale);
        shaped_width >= width && width >= content
    }

    /// Records a text change: drops the measure cache and the shaped result.
    fn text_changed(&mut self) {
        self.cache.clear();
        self.shaped_width = None;
        self.dirty = true;
        if let Some(cache) = &mut self.parley_cache {
            cache.invalidate();
        }
        if let Some(cuts) = &mut self.ellipsis_cuts {
            cuts.invalidate();
        }
    }
}

/// Number of widths a [`MeasureCache`] keeps.
const MEASURE_CACHE_LEN: usize = 8;

/// Fixed-capacity `(logical avail width -> logical size)` cache shared by the
/// wrapped-text and rich-text measure hooks. A resize sweep overwrites the oldest
/// entry in place, so the cache never spills to the heap or shifts its entries.
#[derive(Clone, Copy)]
pub(crate) struct MeasureCache {
    entries: [(f32, Size); MEASURE_CACHE_LEN],
    len: u8,
    /// Slot the next insert overwrites once the cache is full (the oldest).
    oldest: u8,
}

impl Default for MeasureCache {
    fn default() -> Self {
        Self {
            entries: [(0.0, Size::default()); MEASURE_CACHE_LEN],
            len: 0,
            oldest: 0,
        }
    }
}

impl MeasureCache {
    pub(crate) fn get(&self, width: f32) -> Option<Size> {
        self.entries[..self.len as usize]
            .iter()
            .find(|(cached, _)| *cached == width)
            .map(|&(_, size)| size)
    }

    pub(crate) fn insert(&mut self, width: f32, size: Size) {
        if (self.len as usize) < MEASURE_CACHE_LEN {
            self.entries[self.len as usize] = (width, size);
            self.len += 1;
        } else {
            self.entries[self.oldest as usize] = (width, size);
            self.oldest = (self.oldest + 1) % MEASURE_CACHE_LEN as u8;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.len = 0;
        self.oldest = 0;
    }
}

#[cfg(test)]
thread_local! {
    /// Counts [`TextLayout::shape`] calls that actually shaped (test-only).
    pub(crate) static SHAPE_CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// A slider's retained range state (SOUL §6.3): what a keyboard/AccessKit
/// `Increment`/`Decrement` adjusts. Lives in the registry (not the scene) because
/// the scene columns carry only render-ready data; min/max never paint directly.
struct SliderState {
    value: f32,
    min: f32,
    max: f32,
    step: f32,
}

/// Retained animation state for one [`LoadingSpinner`]. The visual phase
/// advances in-place; `size` is retained so repaint never needs to inspect
/// builder data.
///
/// `phase` is a *continuous* rotation in `[0,1)` turns sampled from the shared
/// [`SPINNER_MOTION`] declaration against a monotonic clock, so the animation
/// speed is frame-rate independent (one full revolution per 900ms on every
/// display) instead of one discrete segment per frame.
pub(crate) struct SpinnerState {
    pub(crate) phase: f32,
    pub(crate) size: f32,
    pub(crate) animated: bool,
}

#[derive(Clone, Copy)]
struct ProximityRevealState {
    distance: f32,
    visible: bool,
}

#[derive(Clone, Copy)]
struct PrimitiveColorRestore {
    owner: WidgetId,
    index: usize,
    color: Color,
}

/// The sequential-navigation starting point left where a focused control went
/// away (disabled or removed) while focus was not visible. Focus itself is
/// cleared, so Enter and Space do nothing, but the next Tab or Shift+Tab walks
/// on from here as in a browser. `widget` is the control focus would have
/// moved to. `before` is true when it sat after the lost control, so the
/// point lies just before it and Tab lands on it; false when it sat before the
/// lost control, so the point lies just after it and Shift+Tab lands on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavStart {
    pub widget: WidgetId,
    pub before: bool,
}

/// The pending sequential-navigation starting point, if one is set.
pub fn nav_start(runtime: &Runtime) -> Option<NavStart> {
    runtime.with(|rt| rt.borrow().nav_start)
}

/// Sets or clears the sequential-navigation starting point.
pub fn set_nav_start(runtime: &Runtime, start: Option<NavStart>) {
    runtime.with(|rt| rt.borrow_mut().nav_start = start);
}

/// One interaction decoration (focus ring, hover, press) as applied to the scene.
///
/// The primitive ranges it added are tracked here, so removing it never searches
/// the owner's primitives and a decoration is told apart from ordinary paint by
/// position, not by guessing at line widths.
struct AppliedInteraction {
    target: WidgetId,
    /// The node holding the 4-line border stroke, if the style has a border.
    border_owner: Option<WidgetId>,
    /// Primitives that follow the stroke in `border_owner`'s list: other
    /// decorations stacked above it. Counted from the end rather than from the
    /// start because an owner may splice its own paint before the strokes (an
    /// edited text area), which moves the start but not the distance to the end.
    border_tail: usize,
    /// Stroke width, which only validates that the tracked range still holds
    /// this decoration after the node repainted.
    border_width: f32,
    /// Whether a halo stroke ([`crate::widgets::FOCUS_HALO_W`]) lies just before
    /// the ring's stroke, as a keyboard ring has.
    halo: bool,
    foreground: Vec<PrimitiveColorRestore>,
    background: Option<(WidgetId, usize)>,
    /// The paint bounds of `target`'s subtree the decoration was sized from.
    /// A layout pass that changes them lays the decoration again.
    bounds: Rect,
    /// A scroll view target's viewport, which its border outlines. Content
    /// that overflows it keeps `bounds` still while the viewport resizes.
    viewport: Option<Rect>,
    /// The left and right edges, in the target's own layout space, of the clip
    /// the ring was held inside. A window resized under a control moves them
    /// without moving the control.
    clip_sides: (f32, f32),
    /// The top and bottom a ring outside any scroll view was held inside:
    /// the window's, which a resize moves past a control that stays put.
    clip_rows: (f32, f32),
    /// Whether the target showed when the decoration was laid. One laid on
    /// a hidden target is laid again when it shows.
    visible: bool,
}

/// The retained widget-interaction data owned by one [`Runtime`].
#[derive(Default)]
struct WidgetRuntime {
    handlers: SecondaryMap<WidgetId, Handlers>,
    /// Per-tab visual treatment, retained so click-driven selection recolors use
    /// the same classic/navigation surface emitted at build.
    tab_appearances: SecondaryMap<WidgetId, TabAppearance>,
    /// Per-tab size and indicator overrides, retained for the same reason.
    tab_styles: SecondaryMap<WidgetId, TabStyle>,
    /// Optional close button paired with a plain tab. The tab surface is extended
    /// beneath this sibling after layout so the two controls read as one tab.
    tab_close_buttons: SecondaryMap<WidgetId, WidgetId>,
    /// Reorder-enabled tab bars and the tab positions they control. Kept apart
    /// from ordinary drag handlers so local reordering can coexist with docking.
    tab_reorders: SecondaryMap<WidgetId, Option<TabReorderHandler>>,
    tab_reorder_items: SecondaryMap<WidgetId, TabReorderItem>,
    /// Targeted signal readiness for retained dynamic widget producers.  The
    /// closures themselves remain in their type-specific retained state below.
    reactivity: RetainedReactivity,
    attributes: attributes::AttributeBindings,
    button_appearances: SecondaryMap<WidgetId, ButtonAppearance>,
    slots: SecondaryMap<WidgetId, DynSlot>,
    /// Versioned pixel sources that update retained image atlas regions without
    /// rebuilding the surrounding view tree.
    dynamic_images: SecondaryMap<WidgetId, DynamicImageState>,
    /// Dense index of `dynamic_images` (polled every frame).
    dynamic_image_ids: Vec<WidgetId>,
    /// Atlas regions of pixel images, given back when their node unmounts.
    image_regions: SecondaryMap<WidgetId, TexelRect>,
    /// Reused key snapshot for polling dynamic images without holding the runtime
    /// borrow across application callbacks. This grows only when a mount exceeds
    /// its previous image count, then stays allocation-free on clean frames.
    dynamic_image_scratch: Vec<WidgetId>,
    /// Retained slider range state (SOUL §6.3) — mutated by [`dispatch_adjust`].
    sliders: SecondaryMap<WidgetId, SliderState>,
    /// What the app authored for each control whose live value the user can
    /// change (see `uncontrolled`). Written at build, read only on remount.
    authored: SecondaryMap<WidgetId, u64>,
    /// Per-viewport optional chrome and edge-scrolling behavior.
    scrolls: SecondaryMap<WidgetId, ScrollState>,
    /// Dense mounted-viewport index for wheel routing. `SecondaryMap::keys()`
    /// scans its sparse capacity (and therefore all text rows); this stays
    /// proportional to actual scroll containers instead.
    scroll_ids: Vec<WidgetId>,
    /// Dense mounted-dialog-layer index. Modal checks are part of pointer and
    /// wheel routing, so they must not scan a sparse map whose capacity follows
    /// the total scene size.
    dialog_layer_ids: Vec<WidgetId>,
    /// Active native scrollbar thumb drag, if any.
    scrollbar_pointer: Option<ScrollbarPointerCapture>,
    /// The viewport a finger pans or a fling moves, if any.
    touch_scroll: Option<TouchScroll>,
    /// A widget to scroll into view once the pending layout has run.
    pending_reveal: Option<WidgetId>,
    /// Where Tab and Shift+Tab start while nothing is focused, after a
    /// pointer-modality focus hand-off cleared focus (see [`NavStart`]).
    nav_start: Option<NavStart>,
    /// Held pointer currently inside an enabled viewport edge.
    edge_auto_scroll: Option<EdgeAutoScrollState>,
    /// Indeterminate progress indicators advanced by [`tick_loading_spinners`].
    spinners: SecondaryMap<WidgetId, SpinnerState>,
    /// Dense index of `spinners`, so the per-frame tick walks only spinners
    /// instead of the map's slot capacity (which follows the whole scene).
    spinner_ids: Vec<WidgetId>,
    /// Monotonic instant of the last spinner tick; `None` before the first.
    spinner_clock: Option<Instant>,
    /// Host-pinned time for spinners and scroll debouncing. `None` reads the
    /// wall clock; simulations pin it so time-dependent widgets replay exactly.
    /// Host configuration, so [`reset`] keeps it.
    clock: Option<Instant>,
    /// Instant of the last floating-label tick that moved a label; `None` while
    /// no label transition is running.
    label_clock: Option<Instant>,
    /// A form a submit button or Enter asked to submit, until the app runs the
    /// check (it needs the shaper to repaint fields and the app to move focus).
    pending_submit: Option<WidgetId>,
    /// Pointer-proximity visibility for unobtrusive drag handles.
    proximity_reveals: SecondaryMap<WidgetId, ProximityRevealState>,
    /// Dense index of `proximity_reveals` (walked on every pointer move).
    proximity_ids: Vec<WidgetId>,
    /// Subtrees that report whether the pointer is inside them. See
    /// [`HoverWithin`].
    hover_within: SecondaryMap<WidgetId, HoverWithinState>,
    /// Dense index of `hover_within` (walked on every pointer move).
    hover_within_ids: Vec<WidgetId>,
    /// [`FocusWithin`].
    focus_within: SecondaryMap<WidgetId, FocusWithinState>,
    /// Dense index of `focus_within` (walked on every focus change).
    focus_within_ids: Vec<WidgetId>,
    /// Pre-rasterized hover labels for compact buttons and meaningful images.
    hover_tooltips: SecondaryMap<WidgetId, HoverTooltipState>,
    /// Dense index of `hover_tooltips` (walked on every pointer move).
    tooltip_ids: Vec<WidgetId>,
    /// Nodes that hold only a tooltip's paint (see `register_floating_tooltip`).
    /// Their host's bounds and interaction colours leave them out.
    tooltip_nodes: SecondaryMap<WidgetId, ()>,
    /// The words of each hover tooltip, for tests and tools that read them back.
    /// A tooltip forgotten by [`forget_hover_tooltip`] keeps its buffer here
    /// for the next one, so only entries with a `hover_tooltips` entry count.
    tooltip_labels: SecondaryMap<WidgetId, String>,
    /// Reused while a tooltip's words are shaped, so a cut label laid out
    /// again shapes its tooltip into warm buffers.
    tooltip_shaped: ShapedText,
    /// Reused for the whole text of a cut label between its layout and its
    /// tooltip (`emit_wrapped_paint`).
    tooltip_label_scratch: String,
    /// Reused glyph buffer when splicing a cut label's base primitives while
    /// preserving its already-emitted hover tooltip.
    wrapped_paint_scratch: PaintData,
    /// Hosts of `hover_tooltips` that show only while a drag hovers a drop
    /// target under them (see [`DropTip`]).
    drop_tips: SecondaryMap<WidgetId, ()>,
    /// A tooltip that shows only while the window matches its query (see `Tab::tooltip_when`).
    tooltip_when: SecondaryMap<WidgetId, ResponsiveQuery>,
    /// The host window's logical size, which bounds tooltip placement: a root
    /// laid out wider or taller than the window must not carry tooltips off it.
    /// Host configuration, so [`reset`] keeps it.
    window: Option<Size>,
    /// Set when `window` changes, until the next paint pass re-places tooltips.
    window_resized: bool,
    /// The widget currently wearing the generic keyboard **focus ring** (SOUL §6.3)
    /// — `None` when nothing currently matches the browser-style
    /// `:focus-visible` modality.
    ring: Option<AppliedInteraction>,
    /// Enabled control currently under the pointer. Its lightweight accent wash
    /// and border mirror the native HTML renderer's `:hover` feedback.
    hover: Option<AppliedInteraction>,
    /// Control held by a pointer press. Uses the theme's active interaction
    /// channels and is cleared on release without rebuilding widget paint.
    active: Option<AppliedInteraction>,
    /// Deferred-paint config for wrapping/aligned/ellipsis text leaves (SOUL §8.1).
    text_layouts: SecondaryMap<WidgetId, TextLayout>,
    /// Retained editing state (value + caret/anchor) per text input (SOUL §6.3) —
    /// owned by [`text_edit`], populated at build, mutated by the edit dispatches.
    edits: SecondaryMap<WidgetId, text_edit::EditState>,
    /// Dense index of `edits`, for the floating-label animation checks that run
    /// every frame.
    edit_ids: Vec<WidgetId>,
    /// Mounted searchable option rows keyed by their editable combo-box field.
    /// Filtering these retained rows avoids rebuilding the host view on each key.
    comboboxes: SecondaryMap<WidgetId, selection::ComboBoxState>,
    /// How each dropdown trigger was painted, so choosing an option can
    /// repaint the trigger's label in place.
    dropdown_triggers: SecondaryMap<WidgetId, selection::TriggerPaint>,
    /// Triggers whose chosen option changed since the last frame.
    dropdown_relabels: Vec<WidgetId>,
    /// Retained document + deferred-paint state per rich text view (SOUL §8.1) —
    /// owned by [`rich`], populated at build, re-flowed by measure/emit.
    rich: SecondaryMap<WidgetId, rich::RichState>,
    /// Link child nodes of rich text views, keyed by the node: their owner and
    /// line boxes, for hit testing and paint anchoring.
    rich_links: SecondaryMap<WidgetId, rich::RichLinkNode>,
    /// Content-sized decorated containers repaint from their post-layout boxes.
    panels: SecondaryMap<WidgetId, panel::PanelState>,
    /// Retained virtual-list shells. The list module owns their keyed row
    /// reconciliation and post-layout height feedback; the runtime only owns
    /// their lifetime alongside every other mounted widget behaviour.
    virtual_lists: Vec<Box<dyn virtual_list::MountedVirtualList>>,
    /// The control a refreshed virtual-list row rebuilt in place of the one that had
    /// focus, and whether that one wore the ring. The app focuses it after the pass.
    row_refocus: Option<(WidgetId, bool)>,
    /// The refocus gives back focus a rebuild of the whole tree carried to a list
    /// mounted again: continuity, so it does not scroll.
    row_refocus_kept: bool,
    /// Retained multi-line editing state per text area (SOUL §6.3) — owned by
    /// [`text_area`], populated at build, mutated by the edit dispatches.
    areas: SecondaryMap<WidgetId, text_area::AreaState>,
    /// Pooled id scratch for the per-frame text-area passes, so a clean frame
    /// over any number of areas allocates nothing (SOUL §1 directive 1).
    area_scratch: Vec<WidgetId>,
    /// Emptied foreground-restore buffers, reused by the next decoration that
    /// recolours text so hover changes allocate nothing once warm.
    restore_pool: Vec<Vec<PrimitiveColorRestore>>,
    /// Pooled id scratch for the post-layout wrapped and rich text passes.
    layout_scratch: Vec<WidgetId>,
    /// Modal/modeless overlay behavior and paint for dialog layers.
    dialog_layers: SecondaryMap<WidgetId, dialog::DialogLayerState>,
    /// Surface paint configuration for semantic dialog panels.
    dialog_panels: SecondaryMap<WidgetId, dialog::DialogPanelState>,
    /// Active title-bar move or resize-handle pointer capture.
    dialog_pointer: Option<dialog::DialogPointerCapture>,
    /// Behavior and last-known geometry of each mounted spotlight layer.
    spotlights: SecondaryMap<WidgetId, spotlight::SpotlightState>,
    /// Dense index of `spotlights`, walked once per frame.
    spotlight_ids: Vec<WidgetId>,
    /// A possible/active content drag. The source survives pointer movement even
    /// when the cursor leaves its laid-out rect; `hovered` is decorated as the
    /// current drop preview.
    drag_pointer: Option<DragPointerCapture>,
    /// The glyphs a moving drag faded on its source, with their colors.
    drag_veil: Vec<(WidgetId, usize, Color)>,
    /// The splitter the pointer rests on, painted in its guide color.
    splitter_hover: Option<WidgetId>,
    /// async SVG rasterizations submitted by this runtime and not yet received
    /// back (SOUL §8.1 image pipeline) — the `drain`/`settle` progress gate.
    svg_pending: usize,
    /// the mount generation stamped on raster jobs; [`reset`] bumps it, so a
    /// completion that outlives its tree is dropped rather than written into a
    /// reused [`WidgetId`]'s atlas rect.
    svg_generation: u64,
    /// this runtime's completion mailbox (sender cloned into each job; created
    /// lazily with the first submission).
    svg_reply: Option<(
        std::sync::mpsc::Sender<svg::SvgDone>,
        std::sync::mpsc::Receiver<svg::SvgDone>,
    )>,
}

/// App-owned retained widget behavior.
///
/// The scene remains render-ready and `Send`; this UI-thread handle owns the
/// non-`Send` callbacks and editing state associated with one mounted app. It is
/// passed explicitly through build and dispatch interfaces.
#[derive(Clone, Default)]
pub struct Runtime {
    inner: Rc<RefCell<WidgetRuntime>>,
    context_menu: context_menu::Runtime,
    terminal_grid: terminal_grid::Runtime,
    themes: theme::Runtime,
    pub(crate) templates: hot_reload::TemplateRegistry,
}

impl Runtime {
    pub fn new() -> Self {
        Self::default()
    }

    fn with<R>(&self, access: impl FnOnce(&RefCell<WidgetRuntime>) -> R) -> R {
        access(&self.inner)
    }

    pub(crate) fn same_instance(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    pub(crate) fn has_authored(&self, id: WidgetId) -> bool {
        self.inner.borrow().authored.contains_key(id)
    }

    pub(crate) fn any_authored(&self) -> bool {
        !self.inner.borrow().authored.is_empty()
    }

    /// Evaluates a just-mounted dynamic producer under a targeted signal
    /// subscription.  Its private counterpart drains only ready widget ids at
    /// frame time; public widget constructors stay unchanged.
    pub(crate) fn track_dynamic_initial<R>(&self, id: WidgetId, producer: impl FnOnce() -> R) -> R {
        let subscription = self.with(|rt| rt.borrow_mut().reactivity.subscribe(id));
        subscription.track(producer)
    }

    pub(crate) fn track_dynamic<R>(&self, id: WidgetId, producer: impl FnOnce() -> R) -> R {
        let subscription = self
            .with(|rt| rt.borrow().reactivity.subscription(id))
            .expect("mounted dynamic producer must retain its subscription");
        subscription.track(producer)
    }

    pub(crate) fn take_ready_dynamic_ids(&self) -> Vec<u64> {
        self.with(|rt| rt.borrow_mut().reactivity.take_ready())
    }

    pub(crate) fn return_ready_dynamic_ids(&self, ids: Vec<u64>) {
        self.with(|rt| rt.borrow_mut().reactivity.return_ready(ids));
    }

    pub(crate) fn has_dialogs(&self) -> bool {
        self.with(|rt| {
            let rt = rt.borrow();
            !rt.dialog_panels.is_empty() || rt.dialog_pointer.is_some()
        })
    }

    pub(crate) fn has_scrolls(&self) -> bool {
        self.with(|rt| !rt.borrow().scrolls.is_empty())
    }

    /// Snapshot of which optional widget subsystems are present in this app,
    /// gathered in one runtime borrow so `App::settle_frame` skips empty passes.
    pub(crate) fn frame_activity(&self) -> FrameActivity {
        let mut bits = 0u32;
        self.with(|rt| {
            let rt = rt.borrow();
            if rt.pending_submit.is_some() {
                bits |= FrameActivity::PENDING_SUBMIT;
            }
            if rt.attributes.has_entries() {
                bits |= FrameActivity::REACTIVE_ATTRS;
            }
            if !rt.reactivity.is_empty() {
                bits |= FrameActivity::DYNAMIC_SLOTS;
            }
            if !rt.dropdown_relabels.is_empty() {
                bits |= FrameActivity::DROPDOWN_RELABELS;
            }
            if !rt.dynamic_image_ids.is_empty() {
                bits |= FrameActivity::DYNAMIC_IMAGES;
            }
            if rt.edge_auto_scroll.is_some() {
                bits |= FrameActivity::EDGE_AUTO_SCROLL;
            }
            if rt.touch_scroll.is_some() {
                bits |= FrameActivity::TOUCH_FLING;
            }
            if !rt.spinner_ids.is_empty() {
                bits |= FrameActivity::SPINNERS;
            }
            if !rt.edit_ids.is_empty() {
                bits |= FrameActivity::FLOATING_LABELS;
            }
            if rt.svg_pending > 0 {
                bits |= FrameActivity::SVG_PENDING;
            }
            if !rt.spotlight_ids.is_empty() {
                bits |= FrameActivity::SPOTLIGHTS;
            }
            if !rt.virtual_lists.is_empty() {
                bits |= FrameActivity::VIRTUAL_LISTS;
            }
            if rt.row_refocus.is_some() {
                bits |= FrameActivity::ROW_REFOCUS;
            }
            if rt.pending_reveal.is_some() {
                bits |= FrameActivity::PENDING_REVEAL;
            }
            if !rt.areas.is_empty() {
                bits |= FrameActivity::TEXT_AREAS;
            }
            if rt.attributes.has_colors() {
                bits |= FrameActivity::REACTIVE_COLORS;
            }
        });
        if self.terminal_grid.has_any() {
            bits |= FrameActivity::TERMINAL_GRIDS;
        }
        FrameActivity(bits)
    }
}

/// Bitmask of optional widget subsystems active in a [`Runtime`].
#[derive(Clone, Copy)]
pub(crate) struct FrameActivity(u32);

impl FrameActivity {
    pub(crate) const PENDING_SUBMIT: u32 = 1 << 0;
    pub(crate) const REACTIVE_ATTRS: u32 = 1 << 1;
    pub(crate) const DYNAMIC_SLOTS: u32 = 1 << 2;
    pub(crate) const DROPDOWN_RELABELS: u32 = 1 << 3;
    pub(crate) const DYNAMIC_IMAGES: u32 = 1 << 4;
    pub(crate) const EDGE_AUTO_SCROLL: u32 = 1 << 5;
    pub(crate) const SPINNERS: u32 = 1 << 6;
    pub(crate) const FLOATING_LABELS: u32 = 1 << 7;
    pub(crate) const SVG_PENDING: u32 = 1 << 8;
    pub(crate) const SPOTLIGHTS: u32 = 1 << 9;
    pub(crate) const VIRTUAL_LISTS: u32 = 1 << 10;
    pub(crate) const ROW_REFOCUS: u32 = 1 << 11;
    pub(crate) const PENDING_REVEAL: u32 = 1 << 12;
    pub(crate) const TERMINAL_GRIDS: u32 = 1 << 13;
    pub(crate) const TEXT_AREAS: u32 = 1 << 14;
    pub(crate) const REACTIVE_COLORS: u32 = 1 << 15;
    pub(crate) const TOUCH_FLING: u32 = 1 << 16;

    #[inline]
    pub(crate) fn has(self, flag: u32) -> bool {
        (self.0 & flag) != 0
    }
}

/// Clears one app's widget-interaction runtime (SOUL §3.3). Call before a fresh
/// mount (and in tests) so stale handlers/slots from a prior tree cannot alias
/// reused [`WidgetId`]s.
pub fn reset(runtime: &Runtime) {
    hot_reload::reset(runtime);
    clear_scoped_themes(runtime);
    context_menu::reset(runtime);
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        rt.handlers.clear();
        rt.tab_appearances.clear();
        rt.tab_styles.clear();
        rt.tab_close_buttons.clear();
        rt.tab_reorders.clear();
        rt.tab_reorder_items.clear();
        rt.reactivity.clear();
        rt.attributes.clear();
        rt.button_appearances.clear();
        rt.slots.clear();
        rt.dynamic_images.clear();
        rt.image_regions.clear();
        rt.dynamic_image_scratch.clear();
        rt.dynamic_image_ids.clear();
        rt.sliders.clear();
        rt.authored.clear();
        rt.scrolls.clear();
        rt.scroll_ids.clear();
        rt.scrollbar_pointer = None;
        rt.touch_scroll = None;
        rt.pending_reveal = None;
        rt.nav_start = None;
        rt.edge_auto_scroll = None;
        rt.spinners.clear();
        rt.spinner_ids.clear();
        rt.spinner_clock = None;
        rt.label_clock = None;
        rt.pending_submit = None;
        rt.proximity_reveals.clear();
        rt.proximity_ids.clear();
        rt.hover_within.clear();
        rt.hover_within_ids.clear();
        rt.focus_within.clear();
        rt.focus_within_ids.clear();
        rt.hover_tooltips.clear();
        rt.tooltip_labels.clear();
        rt.drop_tips.clear();
        rt.tooltip_ids.clear();
        rt.tooltip_nodes.clear();
        rt.tooltip_when.clear();
        rt.ring = None;
        rt.hover = None;
        rt.active = None;
        rt.text_layouts.clear();
        terminal_grid::reset(runtime);
        rt.edits.clear();
        rt.edit_ids.clear();
        rt.comboboxes.clear();
        rt.dropdown_triggers.clear();
        rt.dropdown_relabels.clear();
        rt.rich.clear();
        rt.rich_links.clear();
        rt.panels.clear();
        rt.virtual_lists.clear();
        rt.areas.clear();
        rt.dialog_layers.clear();
        rt.dialog_layer_ids.clear();
        rt.dialog_panels.clear();
        rt.dialog_pointer = None;
        rt.spotlights.clear();
        rt.spotlight_ids.clear();
        rt.drag_pointer = None;
        rt.splitter_hover = None;
        // In-flight rasterizations belong to the torn-down tree: bump the generation
        // so their completions are drained-and-dropped, never written into a reused
        // WidgetId's rect. `svg_pending` stays — the replies still arrive.
        rt.svg_generation += 1;
    });
}

/// Removes every widget-runtime record owned by a detached scene subtree.
///
/// The scene and widget runtime deliberately use parallel columns. Structural
/// replacement must therefore retire both sides before a SlotMap slot can be
/// reused. State belonging to nodes outside `nodes` is left untouched.
pub fn purge_nodes(runtime: &Runtime, scene: &mut Scene, nodes: &[WidgetId]) {
    // One membership structure for the whole purge, so every dense index below is
    // filtered in a single pass instead of once per removed node.
    let removed_set: rustc_hash::FxHashSet<WidgetId> = nodes.iter().copied().collect();
    let removed = |id: WidgetId| removed_set.contains(&id);

    drag::abandon_drag(runtime, scene, removed);
    let ring = runtime.with(|rt| rt.borrow().ring.as_ref().map(|state| state.target));
    if ring.is_some_and(&removed) {
        let _ = strip_focus_decoration(runtime, scene, ring.expect("checked above"));
    }
    let hover = runtime.with(|rt| rt.borrow().hover.as_ref().map(|state| state.target));
    if hover.is_some_and(&removed) {
        let _ = strip_hover_decoration(runtime, scene);
    }
    let active = runtime.with(|rt| rt.borrow().active.as_ref().map(|state| state.target));
    if active.is_some_and(&removed) {
        let _ = strip_active_decoration(runtime, scene);
    }

    // A decoration whose target stays mounted can still have laid its pieces
    // on descendants that go: a ring on a scroll view recolours the rows
    // inside it, and a virtual list recycles those rows. Their paint goes with
    // them, so forget the records rather than strip paint that is gone.
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let rt = &mut *rt;
        for decoration in [&mut rt.ring, &mut rt.active, &mut rt.hover]
            .into_iter()
            .flatten()
        {
            decoration
                .foreground
                .retain(|restore| !removed(restore.owner));
            if decoration.border_owner.is_some_and(&removed) {
                decoration.border_owner = None;
            }
            if decoration
                .background
                .is_some_and(|(owner, _)| removed(owner))
            {
                decoration.background = None;
            }
        }
    });

    context_menu::purge_nodes(runtime, nodes);
    terminal_grid::purge_nodes(runtime, scene, nodes);
    forget_node_themes(runtime, nodes);

    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        if rt.pending_submit.is_some_and(&removed) {
            rt.pending_submit = None;
        }
        macro_rules! purge_map {
            ($map:expr) => {
                if !$map.is_empty() {
                    for &id in nodes {
                        $map.remove(id);
                    }
                }
            };
        }
        purge_map!(rt.handlers);
        purge_map!(rt.tab_appearances);
        purge_map!(rt.tab_styles);
        purge_map!(rt.tab_close_buttons);
        purge_map!(rt.tab_reorders);
        purge_map!(rt.tab_reorder_items);
        for &id in nodes {
            rt.reactivity.forget(id);
            rt.attributes.forget(id);
        }
        purge_map!(rt.button_appearances);
        purge_map!(rt.slots);
        // Image regions go back to the atlas, so a remounted image of the
        // same size reuses them instead of growing it.
        if !rt.dynamic_images.is_empty() {
            for &id in nodes {
                if let Some(texels) = rt.dynamic_images.remove(id).and_then(|state| state.texels) {
                    scene.images_mut().free(texels);
                }
            }
        }
        if !rt.image_regions.is_empty() {
            for &id in nodes {
                if let Some(texels) = rt.image_regions.remove(id) {
                    scene.images_mut().free(texels);
                }
            }
        }
        purge_map!(rt.sliders);
        purge_map!(rt.authored);
        purge_map!(rt.scrolls);
        purge_map!(rt.spinners);
        purge_map!(rt.proximity_reveals);
        purge_map!(rt.hover_within);
        purge_map!(rt.focus_within);
        purge_map!(rt.hover_tooltips);
        purge_map!(rt.tooltip_labels);
        purge_map!(rt.tooltip_nodes);
        purge_map!(rt.drop_tips);
        purge_map!(rt.tooltip_when);
        purge_map!(rt.text_layouts);
        purge_map!(rt.edits);
        purge_map!(rt.comboboxes);
        purge_map!(rt.dropdown_triggers);
        purge_map!(rt.rich);
        purge_map!(rt.rich_links);
        purge_map!(rt.panels);
        purge_map!(rt.areas);
        purge_map!(rt.dialog_layers);
        purge_map!(rt.dialog_panels);
        purge_map!(rt.spotlights);
        rt.scroll_ids.retain(|id| !removed(*id));
        rt.spotlight_ids.retain(|id| !removed(*id));
        rt.dialog_layer_ids.retain(|id| !removed(*id));
        rt.spinner_ids.retain(|id| !removed(*id));
        rt.proximity_ids.retain(|id| !removed(*id));
        rt.hover_within_ids.retain(|id| !removed(*id));
        rt.focus_within_ids.retain(|id| !removed(*id));
        rt.tooltip_ids.retain(|id| !removed(*id));
        rt.dynamic_image_ids.retain(|id| !removed(*id));
        rt.edit_ids.retain(|id| !removed(*id));
        rt.dynamic_image_scratch.retain(|id| !removed(*id));
        if rt
            .scrollbar_pointer
            .is_some_and(|capture| removed(capture.id))
        {
            rt.scrollbar_pointer = None;
        }
        if rt.touch_scroll.is_some_and(|touch| removed(touch.id)) {
            rt.touch_scroll = None;
        }
        if rt
            .edge_auto_scroll
            .is_some_and(|capture| removed(capture.id))
        {
            rt.edge_auto_scroll = None;
        }
        if rt
            .dialog_pointer
            .is_some_and(|capture| removed(capture.panel))
        {
            rt.dialog_pointer = None;
        }
        if rt.drag_pointer.is_some_and(|capture| {
            removed(capture.source)
                || capture
                    .hovered
                    .is_some_and(|hover| removed(hover.target) || removed(hover.preview))
        }) {
            rt.drag_pointer = None;
        }
    });
}

/// Restores user-owned retained state for one semantic counterpart across a
/// structural remount. This includes editable caret/selection state and a
/// matching text input's in-flight floating-label position. It also carries an
/// animated loading spinner's current phase when its replacement is animated;
/// replacement-authored state remains authoritative for static spinners.
///
/// Call this before focusing or rendering the replacement. Caret/selection
/// state is copied only when both widgets have the same kind and controlled
/// value, so application-driven value changes keep their fresh selection.
pub fn inherit_remount_state(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    previous_runtime: &Runtime,
    previous_id: WidgetId,
) -> bool {
    let inherited_edit =
        text_edit::inherit_edit_selection(runtime, id, previous_runtime, previous_id)
            || text_area::inherit_area_selection(runtime, id, previous_runtime, previous_id);

    // The builder owns a spinner's size and whether it runs. The runtime owns
    // only its progressed phase, so transfer that phase exclusively when both
    // sides are animated. Re-emit immediately: a remount must never leave the
    // retained runtime and rendered fragment describing different frames.
    let previous_phase = previous_runtime.with(|rt| {
        rt.borrow()
            .spinners
            .get(previous_id)
            .filter(|spinner| spinner.animated)
            .map(|spinner| spinner.phase)
    });
    let inherited_spinner = previous_phase.and_then(|phase| {
        runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            let spinner = rt.spinners.get_mut(id)?;
            if !spinner.animated {
                return None;
            }
            spinner.phase = phase;
            Some((spinner.size, phase))
        })
    });
    if let Some((size, phase)) = inherited_spinner {
        basic::emit_spinner_paint(runtime, scene, id, size, phase);
        scene.mark_dirty(id, DirtyFlags::PAINT);
    }

    inherited_edit || inherited_spinner.is_some()
}

/// Batched remount state transfer for a list of `(previous_id, target_id)` pairs.
/// Handles the common unchanged-`TextInput` case in a single borrow pair with zero
/// string clones or per-node `RefCell` churn, delegating edited controls and other
/// widget kinds to [`inherit_control_value`] and [`inherit_remount_state`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn inherit_remount_nodes(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    previous_runtime: &Runtime,
    previous_scene: &Scene,
    pairs: impl IntoIterator<Item = (WidgetId, WidgetId)>,
) {
    let mut deferred: SmallVec<[(WidgetId, WidgetId); 8]> = SmallVec::new();
    if !runtime.same_instance(previous_runtime) {
        previous_runtime.with(|prev_cell| {
            let mut prev_rt = prev_cell.borrow_mut();
            runtime.with(|curr_cell| {
                let mut curr_rt = curr_cell.borrow_mut();
                for (previous_id, target) in pairs {
                    let is_text_input = previous_scene
                        .node(previous_id)
                        .is_some_and(|n| n.kind == WidgetKind::TextInput)
                        && scene
                            .node(target)
                            .is_some_and(|n| n.kind == WidgetKind::TextInput);
                    if !is_text_input {
                        deferred.push((previous_id, target));
                        continue;
                    }
                    let reported = prev_rt
                        .handlers
                        .get(previous_id)
                        .is_some_and(|h| h.input.is_some());
                    let authored = prev_rt.authored.get(previous_id).copied();
                    let Some(prev_edit) = prev_rt.edits.get_mut(previous_id) else {
                        continue;
                    };
                    let changed_by_user = !reported
                        && authored.is_some_and(|authored| authored != text_bits(&prev_edit.value));
                    if changed_by_user {
                        deferred.push((previous_id, target));
                        continue;
                    }
                    if let Some(curr_edit) = curr_rt.edits.get_mut(target) {
                        text_edit::copy_edit_selection(curr_edit, prev_edit);
                    }
                }
            });
        });
    } else {
        deferred.extend(pairs);
    }

    for (previous_id, target) in deferred {
        inherit_control_value(
            runtime,
            scene,
            shaper,
            atlas,
            target,
            previous_runtime,
            previous_scene,
            previous_id,
        );
        inherit_remount_state(runtime, scene, target, previous_runtime, previous_id);
    }
}

/// Whether `id` currently wears the generic keyboard-visible focus decoration.
///
/// Semantic focus and focus visibility are deliberately separate: a pointer can
/// focus a control without producing a keyboard ring. Structural remounts query
/// this bit so they do not accidentally promote pointer focus to keyboard focus.
pub fn focus_ring_visible(runtime: &Runtime, id: WidgetId) -> bool {
    runtime.with(|rt| {
        rt.borrow()
            .ring
            .as_ref()
            .is_some_and(|decoration| decoration.target == id)
    })
}

/// Returns whether the mounted tree contains at least one visible, automatically
/// animated loading spinner. Hidden responsive/tab subtrees must not keep the
/// native event loop and full renderer awake.
pub fn has_loading_spinners(runtime: &Runtime, scene: &Scene) -> bool {
    runtime.with(|rt| {
        let rt = rt.borrow();
        rt.spinner_ids.iter().any(|&id| {
            rt.spinners
                .get(id)
                .is_some_and(|spinner| spinner.animated && scene.is_effectively_visible(id))
        })
    })
}

/// Advances every automatically animated [`LoadingSpinner`] by one deterministic
/// frame and repaints only those nodes. The spinner fragment has stable capacity,
/// so this steady animation path allocates nothing after mount.
pub fn tick_loading_spinners(runtime: &Runtime, scene: &mut Scene) -> bool {
    tick_loading_spinners_at(runtime, scene, Some(now(runtime)))
}

/// Stops spinner time while motion is reduced. The next tick resumes from the
/// frozen frame instead of jumping by the whole pause.
pub fn pause_loading_spinners(runtime: &Runtime) {
    runtime.with(|rt| rt.borrow_mut().spinner_clock = None);
}

/// Pins the clock this runtime's time-dependent widgets read (spinner rotation
/// and trailing scroll callbacks). `None` returns to the wall clock.
pub fn set_clock(runtime: &Runtime, clock: Option<Instant>) {
    runtime.with(|rt| rt.borrow_mut().clock = clock);
}

/// The pinned clock set by [`set_clock`], if any.
pub fn clock(runtime: &Runtime) -> Option<Instant> {
    runtime.with(|rt| rt.borrow().clock)
}

/// The current time for this runtime: the pinned clock, else the wall clock.
pub fn now(runtime: &Runtime) -> Instant {
    clock(runtime).unwrap_or_else(Instant::now)
}

/// [`tick_loading_spinners`] with an explicit clock: the shared
/// [`SPINNER_MOTION`] declaration is sampled at the elapsed time between ticks,
/// so the rotation advances proportionally to real time (frame-rate
/// independent). The first tick after mount or [`pause_loading_spinners`]
/// starts the clock without advancing. Headless callers without a clock pass
/// `None` and advance one nominal frame.
pub fn tick_loading_spinners_at(
    runtime: &Runtime,
    scene: &mut Scene,
    now: Option<Instant>,
) -> bool {
    let frames: SmallVec<[(WidgetId, f32, f32); 8]> = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let step_ms = match now {
            Some(now) => rt
                .spinner_clock
                .map(|last| now.saturating_duration_since(last).as_secs_f32() * 1000.0)
                .unwrap_or(0.0),
            None => SPINNER_FRAME_MS,
        };
        if now.is_some() {
            rt.spinner_clock = now;
        }
        let mut frames = SmallVec::new();
        let rt = &mut *rt;
        for &id in &rt.spinner_ids {
            let Some(spinner) = rt.spinners.get_mut(id) else {
                continue;
            };
            if !spinner.animated || !scene.is_effectively_visible(id) {
                continue;
            }
            let elapsed = spinner.phase * SPINNER_MOTION.duration_ms + step_ms;
            spinner.phase = SPINNER_MOTION.progress(elapsed);
            frames.push((id, spinner.size, spinner.phase));
        }
        frames
    });
    for &(id, size, phase) in &frames {
        basic::emit_spinner_paint(runtime, scene, id, size, phase);
        scene.mark_dirty(id, DirtyFlags::PAINT);
    }
    !frames.is_empty()
}
