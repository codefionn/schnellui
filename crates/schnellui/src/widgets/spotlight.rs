//! Spotlights: an on-screen highlight that points at one element, for tutorials
//! and coach marks.
//!
//! A spotlight is built as a retained overlay like a dialog:
//! `SpotlightLayer (window overlay) → stage → SpotlightCallout (semantic surface)`.
//! The layer paints the dim, the ring and the callout's arrow in window space,
//! four primitives at most, and takes the pointer wherever the dim covers. The
//! callout is an ordinary container holding real widgets (heading, wrapped
//! message, the app's buttons), so those keep their own roles and handlers.
//!
//! Nothing here asks for layout after the first pass. Each frame
//! [`update_spotlights`] resolves the target's visual rectangle in window space
//! (layout rect, scroll offsets and the clips that cut it), compares it with the
//! last one and, only if it moved, rewrites the layer's primitives in place
//! ([`Scene::paint_range_mut`], so the primitive count never changes) and slides the
//! callout by its composite translation. A scroll or a window resize costs a
//! re-composite and a few primitives, never a relayout, and a clean frame
//! allocates nothing.

use std::borrow::Cow;

use schnellui::a11y::Role;
use schnellui::layout::{Align, Container, ContainerStyle, EdgeInsets, FlexChild, Justify};
use schnellui::scene::{
    Color, ComponentRef, Point, Primitive, Rect, Scene, Size, WidgetId, WidgetKind,
};
use schnellui::text::TextShaper;

use crate::widgets::{
    panel, remember_subtree_theme, reveal_widget, theme, theme_for, with_theme, AnyView, BuildCtx,
    Button, ButtonAppearance, ClickHandler, Divider, Flex, ResolvedSpotlightStyle, Row,
    SpotlightStyle, Text, Theme, View, WrapMode,
};

/// Above modal dialogs (20) and context menus and dropdown popups (30), so a
/// spotlight can point into a dialog or at an open menu.
pub(crate) const SPOTLIGHT_OVERLAY_LEVEL: u8 = 40;

/// Above a spotlight: an element marked exempt (see `View::above_spotlight`)
/// and a dialog that asks for it (`Dialog::above_spotlight`) paint and take
/// input over every dim.
pub(crate) const EXEMPT_OVERLAY_LEVEL: u8 = 50;

/// Room kept between the callout and the window edge, and the layer's padding.
const MARGIN: f32 = 12.0;
/// Air between the arrow's tip and the hole.
const ARROW_AIR: f32 = 4.0;
/// The gap between a callout's heading, message and children.
const CALLOUT_GAP: f32 = 6.0;

/// Where the callout goes relative to the target.
///
/// `Start` and `End` are the left and right sides: the layout engine has
/// no right-to-left flow yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpotlightPlacement {
    /// The first side that fits, trying below, above, end, then start. When none
    /// fits, the side with the most room.
    #[default]
    Auto,
    Above,
    Below,
    Start,
    End,
}

/// The side of the target a callout sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Below,
    Above,
    End,
    Start,
}

impl Side {
    fn opposite(self) -> Side {
        match self {
            Side::Below => Side::Above,
            Side::Above => Side::Below,
            Side::End => Side::Start,
            Side::Start => Side::End,
        }
    }
}

/// What a spotlight shows right now, in window coordinates. For tests and
/// agents (see `App::spotlights`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpotlightInfo {
    /// The lit area around the target, padding included. `None` while the target
    /// is unresolved, hidden, empty or scrolled out of sight.
    pub hole: Option<Rect>,
    /// The callout's box. `None` for a bare highlight.
    pub callout: Option<Rect>,
    /// The point of the callout's arrow. `None` without an arrow or a target.
    pub pointer_tip: Option<Point>,
}

/// A highlight that points at one component, with an optional callout.
///
/// ```ignore
/// let save = ComponentRef::new();
/// // somewhere in the tree: Button::new("Save").with_ref(save)
/// Spotlight::new(save)
///     .title("Save your work")
///     .message("Press Save to keep your changes.")
///     .child(Row::new().child(Button::new("Next")))
///     .on_dismiss(move || step.set(None))
/// ```
///
/// Declare it anywhere in a view tree. It portals to the root like a fixed
/// [`Dialog`](crate::widgets::Dialog) and sits above modal dialogs and menus. Its
/// presence in the tree is its visibility: step a tutorial by remounting or
/// with a structural update, as with dialogs.
///
/// Dimming leaves a hole around the target. Pointer input in the hole reaches
/// whatever is under it, so the target stays usable; input anywhere else stops
/// at the spotlight. Keyboard focus is not moved. The callout is a non-modal
/// dialog (`Role::Dialog`) named by its title, and the target gets an
/// AccessKit `described_by` relation to its message.
///
/// A target that cannot be found, is hidden, empty or scrolled out of view has
/// no hole, ring or arrow. The callout is centred in the window and a dim
/// covers it all. On first show the target is scrolled into view once.
pub struct Spotlight {
    target: ComponentRef,
    title: Option<Cow<'static, str>>,
    message: Option<Cow<'static, str>>,
    children: Vec<AnyView>,
    placement: SpotlightPlacement,
    dim: bool,
    ring: bool,
    pointer: bool,
    style: SpotlightStyle,
    max_width: f32,
    on_dismiss: Option<ClickHandler>,
    modal: bool,
    dismiss_on_escape: bool,
    dismiss_on_backdrop: bool,
    above: bool,
    dialog: Option<DialogLook>,
}

/// What makes a spotlight's callout a dialog: the chrome and roles of an
/// explainer [`Dialog`](crate::widgets::Dialog).
#[derive(Clone, Copy)]
pub(crate) struct DialogLook {
    pub(crate) alert: bool,
    /// A big heading, a divider under it and a close button.
    pub(crate) decorated: bool,
    pub(crate) gap: f32,
}

impl Spotlight {
    /// A spotlight on the node tagged with `target` (see `View::with_ref`).
    pub fn new(target: ComponentRef) -> Spotlight {
        Spotlight {
            target,
            title: None,
            message: None,
            children: Vec::new(),
            placement: SpotlightPlacement::Auto,
            dim: true,
            ring: true,
            pointer: true,
            style: SpotlightStyle::AUTO,
            max_width: 320.0,
            on_dismiss: None,
            modal: false,
            dismiss_on_escape: true,
            dismiss_on_backdrop: true,
            above: false,
            dialog: None,
        }
    }

    /// Overrides single tokens of the theme's [`SpotlightStyle`] for this
    /// spotlight. Tokens left `None` keep following the theme.
    pub fn style(mut self, style: SpotlightStyle) -> Spotlight {
        self.style = style.over(self.style);
        self
    }

    /// The dim's colour, over the theme's.
    pub fn scrim(mut self, color: Color) -> Spotlight {
        self.style.scrim = Some(color);
        self
    }

    /// The ring's colour, over the theme's.
    pub fn ring_color(mut self, color: Color) -> Spotlight {
        self.style.ring = Some(color);
        self
    }

    /// Takes the pointer in the hole too, so the target is not usable while
    /// the step is up. Off by default.
    pub fn modal(mut self, modal: bool) -> Spotlight {
        self.modal = modal;
        self
    }

    /// Puts the whole spotlight over any other, and over elements marked
    /// [`above_spotlight`](crate::widgets::View::above_spotlight).
    pub fn above_spotlight(mut self) -> Spotlight {
        self.above = true;
        self
    }

    /// Whether Escape calls the dismiss handler. On by default.
    pub fn dismiss_on_escape(mut self, enabled: bool) -> Spotlight {
        self.dismiss_on_escape = enabled;
        self
    }

    /// Whether a press on the dim calls the dismiss handler. On by default.
    pub fn dismiss_on_backdrop(mut self, enabled: bool) -> Spotlight {
        self.dismiss_on_backdrop = enabled;
        self
    }

    /// Dresses the callout as a dialog (see [`Dialog::explains`](crate::widgets::Dialog::explains)).
    pub(crate) fn dialog_look(mut self, look: DialogLook) -> Spotlight {
        self.dialog = Some(look);
        self
    }

    /// The callout's heading, and its accessible name.
    pub fn title(mut self, title: impl Into<Cow<'static, str>>) -> Spotlight {
        self.title = Some(title.into());
        self
    }

    /// The callout's body text, word-wrapped. The target is described by it.
    pub fn message(mut self, message: impl Into<Cow<'static, str>>) -> Spotlight {
        self.message = Some(message.into());
        self
    }

    /// Extra callout content below the message, such as a row of Next and Skip
    /// buttons. They are real widgets and keep their handlers.
    pub fn child(mut self, child: impl View) -> Spotlight {
        self.children.push(Box::new(child));
        self
    }

    /// Where the callout goes. An explicit side flips to the opposite one only
    /// when it does not fit.
    pub fn placement(mut self, placement: SpotlightPlacement) -> Spotlight {
        self.placement = placement;
        self
    }

    /// Dims everything except a hole around the target. On by default.
    pub fn dim(mut self, dim: bool) -> Spotlight {
        self.dim = dim;
        self
    }

    /// Draws an accent ring around the target. On by default.
    pub fn ring(mut self, ring: bool) -> Spotlight {
        self.ring = ring;
        self
    }

    /// Draws an arrow from the callout to the target. On by default.
    pub fn pointer(mut self, pointer: bool) -> Spotlight {
        self.pointer = pointer;
        self
    }

    /// How far the hole and ring reach past the target's box.
    pub fn padding(mut self, padding: f32) -> Spotlight {
        self.style.hole_padding = Some(padding.max(0.0));
        self
    }

    /// Corner radius of the hole and ring. Defaults to the theme's control
    /// radius.
    pub fn radius(mut self, radius: f32) -> Spotlight {
        self.style.hole_radius = Some(radius.max(0.0));
        self
    }

    /// The callout's widest extent.
    pub fn max_width(mut self, max_width: f32) -> Spotlight {
        self.max_width = max_width.max(0.0);
        self
    }

    /// Runs when the user presses Escape, or presses and releases on the dim
    /// backdrop. The handler should end the step (set a signal); the host
    /// remount removes the spotlight.
    pub fn on_dismiss(mut self, handler: impl FnMut() + 'static) -> Spotlight {
        self.on_dismiss = Some(Box::new(handler));
        self
    }

    pub fn kind(&self) -> WidgetKind {
        WidgetKind::SpotlightLayer
    }
}

/// Where each primitive of the layer's paint lives, fixed at build.
#[derive(Clone, Copy)]
struct Slots {
    dim: Option<usize>,
    ring: Option<usize>,
    /// The arrow's outline and fill, two consecutive primitives.
    arrow: Option<usize>,
    count: usize,
}

/// Retained behaviour and last-known geometry of one spotlight layer.
pub(crate) struct SpotlightState {
    target: ComponentRef,
    callout: Option<WidgetId>,
    /// The node that describes the target: the message, else the callout.
    body: Option<WidgetId>,
    placement: SpotlightPlacement,
    dim: bool,
    modal: bool,
    dismiss_on_escape: bool,
    dismiss_on_backdrop: bool,
    style: SpotlightStyle,
    slots: Slots,
    on_dismiss: Option<ClickHandler>,
    /// The target is scrolled into view once, the first time it can be.
    revealed: bool,
    /// The target currently marked as described by `body`.
    described: Option<WidgetId>,
    window: Rect,
    info: SpotlightInfo,
    hole_radius: f32,
    arrow: Option<(Point, Side)>,
}

impl View for Spotlight {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let this = *self;
        // Portalled to the top retained ancestor, like a fixed dialog.
        let attach_parent = parent.map(|mut id| {
            while let Some(p) = ctx.scene.node(id).and_then(|n| n.parent) {
                id = p;
            }
            id
        });
        let layer = ctx.scene.insert(WidgetKind::SpotlightLayer, attach_parent);
        ctx.scene.a11y_mut(layer).role = Role::Group.as_u16();
        let level = if this.above {
            EXEMPT_OVERLAY_LEVEL
        } else {
            SPOTLIGHT_OVERLAY_LEVEL
        };
        ctx.scene.set_overlay_level(layer, level);
        let mut layer_style = ContainerStyle::new(Container::Pad(EdgeInsets::all(MARGIN)));
        layer_style.fill = true;
        // As a child, an overlay must not take a flex slot in its host.
        if attach_parent.is_some() {
            layer_style.anchor = Some(Point { x: 0.0, y: 0.0 });
        }
        ctx.layout.set_container(layer, layer_style);
        // Panels, text and the arrow's fill follow the theme the declaration
        // was built under, which a ThemeProvider around it may have changed.
        let runtime = ctx.runtime.clone();
        let ambient = theme(&runtime);
        let style = this.style.resolve(ambient);
        // The callout wears its own surface, text and border: its contents
        // build and repaint under a theme that carries them.
        let callout_theme = Theme {
            surface: style.callout_surface,
            text: style.callout_text,
            outline: style.callout_border,
            ..ambient
        };

        let has_callout =
            this.title.is_some() || this.message.is_some() || !this.children.is_empty();
        let look = this.dialog;
        let closable = this.on_dismiss.is_some() && this.dismiss_on_escape;
        let (callout, body) = if has_callout {
            with_theme(&runtime, callout_theme, || {
                // A stage that lines the callout up at its top-left, as a dialog's does:
                // directly in the layer's padding the callout would stretch to fill it.
                let stage = ctx.scene.insert(WidgetKind::Column, Some(layer));
                ctx.scene.a11y_mut(stage).role = Role::Group.as_u16();
                let mut stage_style = ContainerStyle::new(Container::Column);
                stage_style.fill = true;
                stage_style.justify = Justify::Start;
                stage_style.align = Align::Start;
                ctx.layout.set_container(stage, stage_style);
                let callout = ctx.scene.insert(WidgetKind::SpotlightCallout, Some(stage));
                {
                    let name = this.title.as_deref().or(this.message.as_deref());
                    let a = ctx.scene.a11y_mut(callout);
                    a.role = if look.is_some_and(|look| look.alert) {
                        Role::AlertDialog
                    } else {
                        Role::Dialog
                    }
                    .as_u16();
                    a.name = name.map(str::to_owned);
                }
                let mut callout_style =
                    ContainerStyle::new(Container::Pad(EdgeInsets::all(style.callout_padding)));
                // As wide as its content needs, never wider than the window less its margins.
                callout_style.fit_parent = true;
                ctx.layout.set_container(callout, callout_style);
                ctx.layout.set_flex(
                    callout,
                    FlexChild {
                        max_width: Some(this.max_width),
                        ..FlexChild::default()
                    },
                );
                // Content taller than the window scrolls inside the callout,
                // so every control in it stays in reach.
                let viewport = Box::new(crate::widgets::Scroll::new()).build(ctx, Some(callout));
                // Not a tab stop of its own: Tab goes to the controls in it, and
                // focusing one scrolls it into view.
                let actions = ctx.scene.a11y(viewport).map_or(0, |a| a.actions);
                ctx.scene.a11y_mut(viewport).actions =
                    actions & !crate::widgets::ActionFlags::FOCUS.0;
                let mut viewport_style = ContainerStyle::new(Container::Scroll);
                viewport_style.align = Align::Stretch;
                ctx.layout.set_container(viewport, viewport_style);
                let content = ctx.scene.insert(WidgetKind::Column, Some(viewport));
                ctx.scene.a11y_mut(content).role = Role::Group.as_u16();
                let mut content_style = ContainerStyle::new(Container::Column);
                content_style.gap = look.map_or(CALLOUT_GAP, |look| look.gap);
                content_style.align = Align::Stretch;
                ctx.layout.set_container(content, content_style);
                if let Some(title) = this.title {
                    match look.filter(|look| look.decorated) {
                        Some(_) => {
                            let heading = Text::new(title.clone())
                                .size(18.0)
                                .bold()
                                .wrap(WrapMode::Word);
                            if closable {
                                // A dialog Escape can close also shows how, as a dialog does.
                                let close_runtime = runtime.clone();
                                let close = Button::new(format!("Close {title}"))
                                    .display("×")
                                    .appearance(ButtonAppearance::Ghost)
                                    .text_size(24.0)
                                    .width(36.0)
                                    .height(36.0)
                                    .tooltip(format!("Close {title}"))
                                    .on_click(move || {
                                        fire_dismiss(&close_runtime, layer);
                                    });
                                Box::new(
                                    Row::new()
                                        .align(Align::Center)
                                        .gap(8.0)
                                        .child(Flex::new().grow(1.0).child(heading))
                                        .child(close),
                                )
                                .build(ctx, Some(content));
                            } else {
                                Box::new(heading).build(ctx, Some(content));
                            }
                            Box::new(Divider::new()).build(ctx, Some(content));
                        }
                        None => {
                            Box::new(Text::new(title).size(15.0).bold().wrap(WrapMode::Word))
                                .build(ctx, Some(content));
                        }
                    }
                }
                let message = this.message.map(|message| {
                    Box::new(Text::new(message).size(13.0).wrap(WrapMode::Word))
                        .build(ctx, Some(content))
                });
                for child in this.children {
                    child.build(ctx, Some(content));
                }
                let described = message.unwrap_or(if look.is_some() { content } else { callout });
                (Some(callout), Some(described))
            })
        } else {
            (None, None)
        };
        // Inner claims first: a node the callout's theme took keeps it.
        if let Some(callout) = callout.filter(|_| callout_theme != ambient) {
            remember_subtree_theme(&runtime, ctx.scene, callout, callout_theme);
        }
        remember_subtree_theme(&runtime, ctx.scene, layer, ambient);
        if let Some(callout) = callout {
            panel::register_popup_surface_styled(
                &runtime,
                ctx.scene,
                callout,
                style.callout_radius,
                style.callout_shadow,
            );
        }

        let mut count = 0;
        let mut slot = |wanted: bool, n: usize| {
            wanted.then(|| {
                let at = count;
                count += n;
                at
            })
        };
        let slots = Slots {
            dim: slot(this.dim, 1),
            ring: slot(this.ring, 1),
            arrow: slot(this.pointer && callout.is_some(), 2),
            count: 0,
        };
        let slots = Slots { count, ..slots };
        let state = SpotlightState {
            target: this.target,
            callout,
            body,
            placement: this.placement,
            dim: this.dim,
            modal: this.modal,
            dismiss_on_escape: this.dismiss_on_escape,
            dismiss_on_backdrop: this.dismiss_on_backdrop,
            style: this.style,
            slots,
            on_dismiss: this.on_dismiss,
            revealed: false,
            described: None,
            window: Rect::ZERO,
            info: SpotlightInfo::default(),
            hole_radius: 0.0,
            arrow: None,
        };
        runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            rt.spotlights.insert(layer, state);
            rt.spotlight_ids.push(layer);
        });
        // Reserve the layer's primitives now: later updates only rewrite them.
        let resolved = this.style.resolve(theme_for(&runtime, layer));
        let pd = ctx.scene.paint_mut(layer);
        pd.primitives.clear();
        for prim in paint_slots(slots, &SpotlightState::blank_geometry(), &resolved)
            .into_iter()
            .take(slots.count)
        {
            pd.primitives.push(prim);
        }
        layer
    }
}

/// What a frame resolved for one spotlight.
#[derive(Clone, Copy, PartialEq)]
struct Geometry {
    window: Rect,
    hole: Option<Rect>,
    hole_radius: f32,
    callout: Option<Rect>,
    arrow: Option<(Point, Side)>,
}

impl SpotlightState {
    /// Whether this spotlight takes a pointer at `p` rather than passing it on:
    /// its dim covers the window except the hole, and a modal one takes the
    /// hole too.
    fn swallows(&self, p: Point) -> bool {
        (self.dim || self.modal)
            && self.window.contains(p)
            && (self.modal || !self.info.hole.is_some_and(|hole| hole.contains(p)))
    }

    fn blank_geometry() -> Geometry {
        Geometry {
            window: Rect::ZERO,
            hole: None,
            hole_radius: 0.0,
            callout: None,
            arrow: None,
        }
    }
}

const INVISIBLE: Primitive = Primitive::SolidRect {
    rect: Rect::ZERO,
    color: Color::TRANSPARENT,
    corner_radius: 0.0,
};

/// The layer's primitives for `geometry`: dim, ring, arrow outline, arrow fill, in
/// the slots `slots` names. A part with nothing to show keeps its slot as an
/// invisible rectangle, so the count never changes and an update rewrites
/// primitives in place.
fn paint_slots(
    slots: Slots,
    geometry: &Geometry,
    style: &ResolvedSpotlightStyle,
) -> [Primitive; 4] {
    let mut out = [INVISIBLE; 4];
    if let Some(at) = slots.dim {
        let scrim = style.scrim;
        out[at] = match geometry.hole {
            // One stroke whose inner edge is the hole: a band wider than the
            // window, just inside a rect grown by the same amount.
            Some(hole) => {
                let reach = (geometry.window.width.hypot(geometry.window.height)).ceil() + 16.0;
                Primitive::StrokeRect {
                    rect: Rect::new(
                        hole.x - reach,
                        hole.y - reach,
                        hole.width + 2.0 * reach,
                        hole.height + 2.0 * reach,
                    ),
                    color: scrim,
                    corner_radius: geometry.hole_radius + reach,
                    width: reach,
                }
            }
            None if geometry.window.is_empty() => INVISIBLE,
            None => Primitive::SolidRect {
                rect: geometry.window,
                color: scrim,
                corner_radius: 0.0,
            },
        };
    }
    if let Some(at) = slots.ring {
        if let Some(hole) = geometry.hole {
            out[at] = Primitive::StrokeRect {
                rect: hole,
                color: style.ring,
                corner_radius: geometry.hole_radius,
                width: style.ring_width,
            };
        }
    }
    if let Some(at) = slots.arrow {
        if let Some((center, _)) = geometry.arrow {
            // A square turned 45 degrees: a line quad as long as it is wide.
            let diamond = |side: f32, color: Color| {
                let half = side * 0.5 * std::f32::consts::FRAC_1_SQRT_2;
                Primitive::Line {
                    from: Point {
                        x: center.x - half,
                        y: center.y - half,
                    },
                    to: Point {
                        x: center.x + half,
                        y: center.y + half,
                    },
                    width: side,
                    color,
                }
            };
            let side = style.arrow_size * std::f32::consts::SQRT_2;
            out[at] = diamond(side + 2.0 * style.frame, style.callout_border);
            out[at + 1] = diamond(side, style.callout_surface);
        }
    }
    out
}

/// Where a callout of `size` goes around `hole`, inside `window` less `margin`.
/// `gap` is the space between hole and callout. Returns the callout's box and
/// the side of the target it sits on (`None` when centred for want of a target).
fn place(
    window: Rect,
    hole: Option<Rect>,
    size: Size,
    wanted: SpotlightPlacement,
    gap: f32,
    margin: f32,
) -> (Rect, Option<Side>) {
    let inner = Rect::new(
        window.x + margin,
        window.y + margin,
        (window.width - 2.0 * margin).max(0.0),
        (window.height - 2.0 * margin).max(0.0),
    );
    let Some(hole) = hole else {
        let x = window.x + (window.width - size.width) * 0.5;
        let y = window.y + (window.height - size.height) * 0.5;
        return (Rect::new(x, y, size.width, size.height), None);
    };
    // Room left on a side of the hole, after the gap, against what the callout needs.
    let slack = |side: Side| match side {
        Side::Below => inner.bottom() - (hole.bottom() + gap) - size.height,
        Side::Above => (hole.y - gap) - inner.y - size.height,
        Side::End => inner.right() - (hole.right() + gap) - size.width,
        Side::Start => (hole.x - gap) - inner.x - size.width,
    };
    let order = [Side::Below, Side::Above, Side::End, Side::Start];
    let first = match wanted {
        SpotlightPlacement::Below => Some(Side::Below),
        SpotlightPlacement::Above => Some(Side::Above),
        SpotlightPlacement::End => Some(Side::End),
        SpotlightPlacement::Start => Some(Side::Start),
        SpotlightPlacement::Auto => None,
    };
    let fits = |side: Side| slack(side) >= 0.0;
    let side = match first {
        Some(side) if fits(side) => side,
        Some(side) if fits(side.opposite()) => side.opposite(),
        _ => order
            .into_iter()
            .find(|&side| fits(side))
            // Nothing fits: the side with the most room.
            .unwrap_or_else(|| {
                order.into_iter().fold(order[0], |best, side| {
                    if slack(side) > slack(best) {
                        side
                    } else {
                        best
                    }
                })
            }),
    };
    let centre_x = hole.x + hole.width * 0.5 - size.width * 0.5;
    let centre_y = hole.y + hole.height * 0.5 - size.height * 0.5;
    let (x, y) = match side {
        Side::Below => (centre_x, hole.bottom() + gap),
        Side::Above => (centre_x, hole.y - gap - size.height),
        Side::End => (hole.right() + gap, centre_y),
        Side::Start => (hole.x - gap - size.width, centre_y),
    };
    // Inside the window: the near edge wins when the callout is bigger than the room.
    let clamp = |v: f32, lo: f32, extent: f32, hi: f32| v.min(hi - extent).max(lo);
    let x = clamp(x, inner.x, size.width, inner.right());
    let y = clamp(y, inner.y, size.height, inner.bottom());
    (Rect::new(x, y, size.width, size.height), Some(side))
}

/// The arrow's centre on the callout edge facing the target, aimed at the
/// target's centre and kept off the callout's rounded corners.
fn arrow_at(callout: Rect, hole: Rect, side: Side, radius: f32, reach: f32) -> Point {
    let inset = radius + reach + 2.0;
    let along = |target: f32, start: f32, extent: f32| {
        let (lo, hi) = (start + inset, start + extent - inset);
        if lo > hi {
            start + extent * 0.5
        } else {
            target.clamp(lo, hi)
        }
    };
    let (cx, cy) = (hole.x + hole.width * 0.5, hole.y + hole.height * 0.5);
    match side {
        Side::Below => Point {
            x: along(cx, callout.x, callout.width),
            y: callout.y,
        },
        Side::Above => Point {
            x: along(cx, callout.x, callout.width),
            y: callout.bottom(),
        },
        Side::End => Point {
            x: callout.x,
            y: along(cy, callout.y, callout.height),
        },
        Side::Start => Point {
            x: callout.right(),
            y: along(cy, callout.y, callout.height),
        },
    }
}

/// The tip of an arrow centred at `center` on a callout edge of `side`.
fn arrow_tip(center: Point, side: Side, reach: f32) -> Point {
    match side {
        Side::Below => Point {
            x: center.x,
            y: center.y - reach,
        },
        Side::Above => Point {
            x: center.x,
            y: center.y + reach,
        },
        Side::End => Point {
            x: center.x - reach,
            y: center.y,
        },
        Side::Start => Point {
            x: center.x + reach,
            y: center.y,
        },
    }
}

/// Whether any spotlight is mounted.
pub(crate) fn any_mounted(runtime: &crate::widgets::Runtime) -> bool {
    runtime.with(|rt| !rt.borrow().spotlight_ids.is_empty())
}

/// Marks a view, and everything under it, as above every spotlight: not dimmed
/// and first to take the pointer while a dim covers the page. Build it with
/// [`View::above_spotlight`].
///
/// The element keeps its place in layout, its scroll offsets and clips, its tab
/// order and its accessibility node. Only its painting and hit testing move to
/// the layer above the dims (see `EXEMPT_OVERLAY_LEVEL`). Popups, tooltips and
/// dialogs it opens are overlays of their own and stay under the dim.
pub struct AboveSpotlight {
    child: Option<AnyView>,
}

impl AboveSpotlight {
    pub fn new() -> AboveSpotlight {
        AboveSpotlight { child: None }
    }

    pub fn child(mut self, child: impl View) -> AboveSpotlight {
        self.child = Some(Box::new(child));
        self
    }
}

impl Default for AboveSpotlight {
    fn default() -> Self {
        AboveSpotlight::new()
    }
}

impl View for AboveSpotlight {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let id = self
            .child
            .expect("AboveSpotlight requires one child")
            .build(ctx, parent);
        ctx.scene.set_overlay_level(id, EXEMPT_OVERLAY_LEVEL);
        id
    }
}

/// Whether `id` sits inside a spotlight layer. A spotlight is above a modal
/// dialog, so its controls belong to the modal's input scope.
pub fn in_spotlight(scene: &Scene, id: WidgetId) -> bool {
    let mut current = Some(id);
    while let Some(node_id) = current {
        let Some(node) = scene.node(node_id) else {
            return false;
        };
        if node.kind == WidgetKind::SpotlightLayer {
            return true;
        }
        current = node.parent;
    }
    false
}

/// The `at`th mounted spotlight layer. Walking by index keeps the runtime
/// borrow out of the callbacks each step runs.
fn layer_at(runtime: &crate::widgets::Runtime, at: usize) -> Option<WidgetId> {
    runtime.with(|rt| rt.borrow().spotlight_ids.get(at).copied())
}

/// Sizes every spotlight layer to the window. A layer that merely filled its
/// parent would be as small as the root content, which is not the window unless
/// the app's root fills it. Returns whether a size changed, in which case the
/// caller lays out again (a resize does so anyway).
pub fn fit_spotlight_layers(
    runtime: &crate::widgets::Runtime,
    layout: &mut schnellui::layout::LayoutEngine,
    window: Size,
) -> bool {
    let mut changed = false;
    let mut at = 0;
    while let Some(layer) = layer_at(runtime, at) {
        at += 1;
        let Some(mut style) = layout.container_style(layer) else {
            continue;
        };
        if style.fixed_size == Some(window) && !style.fill {
            continue;
        }
        style.fill = false;
        style.fixed_size = Some(window);
        layout.set_container(layer, style);
        changed = true;
    }
    changed
}

/// Settles every mounted spotlight against the current layout, scroll offsets
/// and window. Runs once per frame after layout; a spotlight whose target did
/// not move costs one ref lookup and a rect resolve. Returns whether anything
/// changed.
pub fn update_spotlights(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
) -> bool {
    let mut changed = false;
    let mut at = 0;
    while let Some(layer) = layer_at(runtime, at) {
        at += 1;
        changed |= update_one(runtime, scene, shaper, layer);
    }
    changed
}

fn update_one(
    runtime: &crate::widgets::Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    layer: WidgetId,
) -> bool {
    let Some(window) = scene
        .layout(layer)
        .map(|b| b.rect)
        .filter(|rect| !rect.is_empty())
    else {
        return false;
    };
    // Copy the configuration out so no borrow is held across scene calls.
    let Some((target_ref, callout, body, placement, overrides, slots, revealed)) =
        runtime.with(|rt| {
            rt.borrow().spotlights.get(layer).map(|s| {
                (
                    s.target,
                    s.callout,
                    s.body,
                    s.placement,
                    s.style,
                    s.slots,
                    s.revealed,
                )
            })
        })
    else {
        return false;
    };
    let target = scene
        .resolve_ref(target_ref)
        .filter(|&id| scene.is_effectively_visible(id));
    if let Some(target) = target.filter(|_| !revealed) {
        if scene.layout(target).is_some_and(|b| !b.rect.is_empty()) {
            runtime.with(|rt| {
                if let Some(s) = rt.borrow_mut().spotlights.get_mut(layer) {
                    s.revealed = true;
                }
            });
            // Once: later scrolling is the user's.
            reveal_widget(runtime, scene, shaper, target);
        }
    }
    let theme = theme_for(runtime, layer);
    let style = overrides.resolve(theme);
    let padding = style.hole_padding;
    let visible = target
        .map(|id| scene.composited_rect(id).intersect(&window))
        .filter(|rect| !rect.is_empty());
    let hole = visible.map(|rect| {
        Rect::new(
            rect.x - padding,
            rect.y - padding,
            rect.width + 2.0 * padding,
            rect.height + 2.0 * padding,
        )
    });
    let hole_radius = hole.map_or(0.0, |hole| {
        let limit = hole.width.min(hole.height) * 0.5;
        style
            .hole_radius
            .unwrap_or_else(|| theme.shape.radius(6.0, hole.height) + padding * 0.5)
            .min(limit)
    });

    let callout_radius = style.callout_radius;
    let mut placed = None;
    let mut arrow = None;
    if let Some(callout) = callout {
        if let Some(own) = scene.layout(callout).map(|b| b.rect) {
            let pointer = slots.arrow.is_some();
            let gap = if pointer {
                style.arrow_size + ARROW_AIR
            } else {
                style.gap
            };
            let (rect, side) = place(
                window,
                hole,
                Size {
                    width: own.width,
                    height: own.height,
                },
                placement,
                gap,
                MARGIN,
            );
            // Slide the callout by its composite translation: the box layout
            // gave it stays, so moving the target never relays out.
            let inherited = scene.overlay_inherited_context(callout).0;
            let mut properties = scene.composite_properties(callout);
            properties.translation = Point {
                x: rect.x - (own.x + inherited.x),
                y: rect.y - (own.y + inherited.y),
            };
            scene.set_composite_properties(callout, properties);
            placed = Some(rect);
            if let (Some(side), Some(hole), true) = (side, hole, pointer) {
                arrow = Some((
                    arrow_at(rect, hole, side, callout_radius, style.arrow_size),
                    side,
                ));
            }
        }
    }

    let geometry = Geometry {
        window,
        hole,
        hole_radius,
        callout: placed,
        arrow,
    };
    let prims = paint_slots(slots, &geometry, &style);
    let mut changed = false;
    for (i, prim) in prims.iter().take(slots.count).enumerate() {
        let stale = scene
            .paint(layer)
            .and_then(|pd| pd.primitives.get(i))
            .is_none_or(|current| current != prim);
        if stale {
            scene.paint_range_mut(layer, i..i + 1)[0] = *prim;
            changed = true;
        }
    }

    // The target is described by the callout's body while it can be seen.
    let wanted = target.zip(body).map(|(target, _)| target);
    let previous = runtime.with(|rt| rt.borrow().spotlights.get(layer).and_then(|s| s.described));
    if previous != wanted {
        if let Some(previous) = previous {
            if scene.described_by(previous) == body {
                scene.set_described_by(previous, None);
            }
        }
        if let (Some(target), Some(body)) = (wanted, body) {
            scene.set_described_by(target, Some(body));
        }
        changed = true;
    }

    runtime.with(|rt| {
        if let Some(s) = rt.borrow_mut().spotlights.get_mut(layer) {
            s.described = wanted;
            s.window = window;
            s.hole_radius = hole_radius;
            s.arrow = arrow;
            s.info = SpotlightInfo {
                hole,
                callout: placed,
                pointer_tip: arrow.map(|(center, side)| arrow_tip(center, side, style.arrow_size)),
            };
        }
    });
    changed
}

/// Every mounted spotlight's current geometry, in mount order. A cold-path
/// read for tests and agents.
pub fn spotlights(runtime: &crate::widgets::Runtime) -> Vec<SpotlightInfo> {
    runtime.with(|rt| {
        let rt = rt.borrow();
        rt.spotlight_ids
            .iter()
            .filter_map(|&id| rt.spotlights.get(id).map(|s| s.info))
            .collect()
    })
}

/// Mounted spotlight layers that can take input, the front one first.
pub(crate) fn layers_front_first(
    runtime: &crate::widgets::Runtime,
    scene: &Scene,
) -> smallvec::SmallVec<[WidgetId; 2]> {
    let mut layers: smallvec::SmallVec<[WidgetId; 2]> = runtime.with(|rt| {
        rt.borrow()
            .spotlight_ids
            .iter()
            .copied()
            .filter(|&id| scene.is_effectively_visible(id))
            .collect()
    });
    layers.sort_by_key(|&id| std::cmp::Reverse((scene.overlay_level(id), scene.overlay_order(id))));
    layers
}

/// Whether the dim of spotlight `layer` takes a pointer at `p`: it covers the window
/// except its hole.
pub(crate) fn swallows(runtime: &crate::widgets::Runtime, layer: WidgetId, p: Point) -> bool {
    runtime.with(|rt| {
        rt.borrow()
            .spotlights
            .get(layer)
            .is_some_and(|s| s.swallows(p))
    })
}

/// Whether any spotlight's dim takes a pointer at `p`, for routes that do not
/// go through the hit test, like the wheel.
pub(crate) fn any_swallows(runtime: &crate::widgets::Runtime, p: Point) -> bool {
    runtime.with(|rt| {
        let rt = rt.borrow();
        rt.spotlight_ids
            .iter()
            .filter_map(|&id| rt.spotlights.get(id))
            .any(|s| s.swallows(p))
    })
}

fn fire_dismiss(runtime: &crate::widgets::Runtime, layer: WidgetId) -> bool {
    let callback = runtime.with(|rt| {
        rt.borrow_mut()
            .spotlights
            .get_mut(layer)
            .and_then(|s| s.on_dismiss.take())
    });
    let Some(mut callback) = callback else {
        return false;
    };
    callback();
    runtime.with(|rt| {
        if let Some(s) = rt.borrow_mut().spotlights.get_mut(layer) {
            s.on_dismiss = Some(callback);
        }
    });
    true
}

/// A press and release on the dim backdrop: dismisses the step.
pub(crate) fn dispatch_backdrop(runtime: &crate::widgets::Runtime, layer: WidgetId) -> bool {
    let allowed = runtime.with(|rt| {
        rt.borrow()
            .spotlights
            .get(layer)
            .is_some_and(|s| s.dismiss_on_backdrop)
    });
    allowed && fire_dismiss(runtime, layer)
}

/// Routes Escape to the front spotlight that has a dismiss handler. `None` when
/// there is none, so Escape goes on to what is below.
pub fn dispatch_spotlight_escape(runtime: &crate::widgets::Runtime, scene: &Scene) -> Option<bool> {
    layers_front_first(runtime, scene)
        .into_iter()
        .find(|&layer| {
            runtime.with(|rt| {
                rt.borrow()
                    .spotlights
                    .get(layer)
                    .is_some_and(|s| s.on_dismiss.is_some() && s.dismiss_on_escape)
            })
        })
        .map(|layer| fire_dismiss(runtime, layer))
}

/// A spotlight layer's paint is owned by [`update_spotlights`]: it is in window
/// space already, so the generic slide to the layout origin must not touch it.
#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
    const SIZE: Size = Size {
        width: 200.0,
        height: 100.0,
    };

    fn side(hole: Rect, wanted: SpotlightPlacement) -> (Rect, Option<Side>) {
        place(WINDOW, Some(hole), SIZE, wanted, 11.0, MARGIN)
    }

    #[test]
    fn auto_prefers_below_then_flips_at_each_window_edge() {
        let mid = Rect::new(350.0, 250.0, 100.0, 40.0);
        assert_eq!(side(mid, SpotlightPlacement::Auto).1, Some(Side::Below));
        let bottom = Rect::new(350.0, 540.0, 100.0, 40.0);
        assert_eq!(side(bottom, SpotlightPlacement::Auto).1, Some(Side::Above));
        // No room above or below: beside it, at the end first.
        let tall = Rect::new(100.0, 10.0, 100.0, 580.0);
        assert_eq!(side(tall, SpotlightPlacement::Auto).1, Some(Side::End));
        let tall_right = Rect::new(600.0, 10.0, 100.0, 580.0);
        assert_eq!(
            side(tall_right, SpotlightPlacement::Auto).1,
            Some(Side::Start)
        );
        let tall_edge = Rect::new(690.0, 10.0, 100.0, 580.0);
        assert_eq!(
            side(tall_edge, SpotlightPlacement::Auto).1,
            Some(Side::Start)
        );
    }

    #[test]
    fn an_explicit_side_flips_only_when_it_does_not_fit() {
        let mid = Rect::new(350.0, 250.0, 100.0, 40.0);
        assert_eq!(side(mid, SpotlightPlacement::Above).1, Some(Side::Above));
        let top = Rect::new(350.0, 10.0, 100.0, 40.0);
        assert_eq!(side(top, SpotlightPlacement::Above).1, Some(Side::Below));
        let right = Rect::new(740.0, 250.0, 50.0, 40.0);
        assert_eq!(side(right, SpotlightPlacement::End).1, Some(Side::Start));
    }

    #[test]
    fn the_callout_stays_inside_the_window_margin() {
        let corner = Rect::new(0.0, 0.0, 30.0, 30.0);
        let (rect, _) = side(corner, SpotlightPlacement::Auto);
        assert!(rect.x >= MARGIN && rect.y >= MARGIN);
        let far = Rect::new(780.0, 580.0, 20.0, 20.0);
        let (rect, _) = side(far, SpotlightPlacement::Auto);
        assert!(rect.right() <= WINDOW.right() - MARGIN + 0.01);
        assert!(rect.bottom() <= WINDOW.bottom() - MARGIN + 0.01);
    }

    #[test]
    fn a_missing_target_centres_the_callout() {
        let (rect, side) = place(WINDOW, None, SIZE, SpotlightPlacement::Auto, 11.0, MARGIN);
        assert_eq!(side, None);
        assert_eq!(rect, Rect::new(300.0, 250.0, 200.0, 100.0));
    }

    #[test]
    fn the_arrow_aims_at_the_target_and_keeps_off_the_corners() {
        let callout = Rect::new(100.0, 100.0, 200.0, 100.0);
        let under = Rect::new(190.0, 20.0, 20.0, 20.0);
        let at = arrow_at(callout, under, Side::Below, 8.0, 7.0);
        assert_eq!((at.x, at.y), (200.0, 100.0));
        let far_left = Rect::new(0.0, 20.0, 20.0, 20.0);
        let at = arrow_at(callout, far_left, Side::Below, 8.0, 7.0);
        assert_eq!(at.x, 100.0 + 8.0 + 7.0 + 2.0);
        let beside = Rect::new(10.0, 130.0, 20.0, 20.0);
        let at = arrow_at(callout, beside, Side::Start, 8.0, 7.0);
        assert_eq!((at.x, at.y), (300.0, 140.0));
        assert_eq!(arrow_tip(at, Side::Start, 7.0).x, 300.0 + 7.0);
    }
}
