use super::*;

const DRAG_HANDLE_SIZE: Size = Size {
    width: 18.0,
    height: 22.0,
};

pub(crate) fn emit_drag_handle(runtime: &Runtime, scene: &mut Scene, id: WidgetId, visible: bool) {
    let rect = scene
        .layout(id)
        .map(|layout| layout.rect)
        .unwrap_or(Rect::new(
            0.0,
            0.0,
            DRAG_HANDLE_SIZE.width,
            DRAG_HANDLE_SIZE.height,
        ));
    let color = theme_for(runtime, id).text_muted;
    let paint = scene.paint_mut(id);
    paint.primitives.clear();
    if !visible {
        return;
    }
    for row in 0..3 {
        for column in 0..2 {
            paint.primitives.push(Primitive::SolidRect {
                rect: Rect::new(
                    rect.x + 5.0 + column as f32 * 6.0,
                    rect.y + 5.0 + row as f32 * 6.0,
                    3.0,
                    3.0,
                ),
                color,
                corner_radius: 1.5,
            });
        }
    }
}

/// A compact six-dot pointer drag handle that stays visually hidden until the
/// cursor comes within its configured proximity. Its layout and hit area remain
/// stable while hidden, so revealing it never causes a relayout.
pub struct DragHandle {
    name: Cow<'static, str>,
    reveal_distance: f32,
    on_drag_start: Option<ClickHandler>,
    on_drag_end: Option<Box<dyn FnMut(bool) + 'static>>,
}

impl DragHandle {
    pub fn new(name: impl Into<Cow<'static, str>>) -> Self {
        Self {
            name: name.into(),
            reveal_distance: 20.0,
            on_drag_start: None,
            on_drag_end: None,
        }
    }

    pub fn reveal_distance(mut self, distance: f32) -> Self {
        self.reveal_distance = distance.max(0.0);
        self
    }

    pub fn on_drag_start(mut self, callback: impl FnMut() + 'static) -> Self {
        self.on_drag_start = Some(Box::new(callback));
        self
    }

    pub fn on_drag_end(mut self, callback: impl FnMut(bool) + 'static) -> Self {
        self.on_drag_end = Some(Box::new(callback));
        self
    }
}

impl View for DragHandle {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let this = *self;
        let id = ctx.scene.insert(WidgetKind::Icon, parent);
        {
            let semantics = ctx.scene.a11y_mut(id);
            semantics.role = Role::Group.as_u16();
            semantics.name = Some(this.name.into_owned());
        }
        ctx.layout
            .set_measure(id, Box::new(|_available| DRAG_HANDLE_SIZE));
        emit_drag_handle(&ctx.runtime, ctx.scene, id, false);
        ctx.runtime.with(|runtime| {
            let mut runtime = runtime.borrow_mut();
            let reveal = ProximityRevealState {
                distance: this.reveal_distance,
                visible: false,
            };
            if runtime.proximity_reveals.insert(id, reveal).is_none() {
                runtime.proximity_ids.push(id);
            }
        });
        with_handlers(&ctx.runtime, id, |handlers| {
            handlers.drag_start = this.on_drag_start;
            handlers.drag_end = this.on_drag_end;
        });
        id
    }
}

/// What a [`Splitter`] keeps between its build and the end of a drag.
pub(crate) struct SplitterState {
    /// The line runs top to bottom and moves along x; else it runs left to
    /// right and moves along y.
    vertical: bool,
    /// How far the line may move back (left or up) and on (right or down).
    range: (f32, f32),
    line: f32,
    color: Color,
    guide: Color,
    /// A short bar across the middle of the line that marks it as a handle.
    grip: Color,
    on_resize: Option<Box<dyn FnMut(f32) + 'static>>,
}

/// How far an arrow key or an accessibility increment moves a splitter.
const SPLITTER_STEP: f32 = 10.0;

/// The grip's length along the line and its thickness across it.
const GRIP_LENGTH: f32 = 40.0;
const GRIP_THICKNESS: f32 = 4.0;

/// The edge between two panes, drawn as a line across its box. Dragging it
/// moves a guide line with the pointer, within [`Splitter::range`], and the
/// release calls [`Splitter::on_resize`] once with the distance moved. The
/// owner then lays the panes out anew; nothing is resized while the pointer
/// moves, so a drag costs one repaint of the guide per move.
pub struct Splitter {
    name: Cow<'static, str>,
    size: Size,
    state: SplitterState,
}

impl Splitter {
    /// A splitter of `size`. A `vertical` one stands between panes side by
    /// side; else between stacked panes.
    pub fn new(name: impl Into<Cow<'static, str>>, size: Size, vertical: bool) -> Self {
        Self {
            name: name.into(),
            size,
            state: SplitterState {
                vertical,
                range: (0.0, 0.0),
                line: 1.0,
                color: Color::TRANSPARENT,
                guide: Color::TRANSPARENT,
                grip: Color::TRANSPARENT,
                on_resize: None,
            },
        }
    }

    /// The line's thickness and color, and the color of the guide a drag moves.
    pub fn line(mut self, thickness: f32, color: Color, guide: Color) -> Self {
        self.state.line = thickness.max(0.0);
        self.state.color = color;
        self.state.guide = guide;
        self
    }

    /// Paints a short rounded bar of `color` across the middle of the line,
    /// so the edge reads as something to drag before the pointer finds it.
    pub fn grip(mut self, color: Color) -> Self {
        self.state.grip = color;
        self
    }

    /// How far a drag may move the line back (left or up) and on (right or down).
    pub fn range(mut self, back: f32, on: f32) -> Self {
        self.state.range = (back.max(0.0), on.max(0.0));
        self
    }

    /// Called on release with the distance the line moved, negative back.
    /// Not called when it ends where it started.
    pub fn on_resize(mut self, f: impl FnMut(f32) + 'static) -> Self {
        self.state.on_resize = Some(Box::new(f));
        self
    }
}

/// Paints a splitter's line, and its guide `offset` away during a drag.
/// A hovered or dragged splitter paints its line in the guide color.
pub(crate) fn emit_splitter(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    offset: Option<f32>,
) {
    let rect = scene.layout(id).map(|layout| layout.rect);
    let line = runtime.with(|rt| {
        let rt = rt.borrow();
        let hovered = rt.splitter_hover == Some(id);
        rt.handlers
            .get(id)
            .and_then(|handlers| handlers.splitter.as_ref())
            .map(|state| {
                (
                    state.vertical,
                    state.line,
                    state.color,
                    state.guide,
                    state.grip,
                    hovered,
                )
            })
    });
    let (Some(rect), Some((vertical, thickness, color, guide, grip, hovered))) = (rect, line)
    else {
        return;
    };
    let lit = hovered || offset.is_some();
    let paint = scene.paint_mut(id);
    paint.primitives.clear();
    paint.origin = Some(Point {
        x: rect.x,
        y: rect.y,
    });
    push_splitter_line(
        &mut paint.primitives,
        rect,
        vertical,
        thickness,
        if lit { guide } else { color },
        if lit && grip.a != 0 { guide } else { grip },
        0.0,
    );
    if let Some(offset) = offset.filter(|&offset| offset != 0.0) {
        paint.primitives.push(Primitive::SolidRect {
            rect: splitter_line_rect(rect, vertical, thickness, offset),
            color: guide,
            corner_radius: 0.0,
        });
    }
    scene.mark_dirty(id, DirtyFlags::PAINT);
}

/// Where a splitter's line of `thickness` sits in `rect`, `offset` along.
fn splitter_line_rect(rect: Rect, vertical: bool, thickness: f32, offset: f32) -> Rect {
    if vertical {
        Rect::new(
            rect.x + ((rect.width - thickness) / 2.0).floor() + offset,
            rect.y,
            thickness,
            rect.height,
        )
    } else {
        Rect::new(
            rect.x,
            rect.y + ((rect.height - thickness) / 2.0).floor() + offset,
            rect.width,
            thickness,
        )
    }
}

/// The line and, when it has a color, the grip across its middle.
fn push_splitter_line(
    primitives: &mut Vec<Primitive>,
    rect: Rect,
    vertical: bool,
    thickness: f32,
    color: Color,
    grip: Color,
    offset: f32,
) {
    primitives.push(Primitive::SolidRect {
        rect: splitter_line_rect(rect, vertical, thickness, offset),
        color,
        corner_radius: 0.0,
    });
    if grip.a == 0 {
        return;
    }
    let across = GRIP_THICKNESS.min(if vertical { rect.width } else { rect.height });
    let along = GRIP_LENGTH.min(if vertical { rect.height } else { rect.width });
    let grip_rect = if vertical {
        Rect::new(
            rect.x + ((rect.width - across) / 2.0).floor() + offset,
            rect.y + ((rect.height - along) / 2.0).floor(),
            across,
            along,
        )
    } else {
        Rect::new(
            rect.x + ((rect.width - along) / 2.0).floor(),
            rect.y + ((rect.height - across) / 2.0).floor() + offset,
            along,
            across,
        )
    };
    primitives.push(Primitive::SolidRect {
        rect: grip_rect,
        color: grip,
        corner_radius: across / 2.0,
    });
}

/// Moves the splitter hover to the splitter `hit` names, if any, and repaints
/// the splitters it left and reached. A splitter being dragged keeps it.
/// Returns whether paint changed.
pub(crate) fn hover_splitter(runtime: &Runtime, scene: &mut Scene, hit: Option<WidgetId>) -> bool {
    let (old, new) = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let is_splitter = |id: WidgetId| {
            rt.handlers
                .get(id)
                .is_some_and(|handlers| handlers.splitter.is_some())
        };
        let dragged = rt
            .drag_pointer
            .map(|capture| capture.source)
            .filter(|&source| is_splitter(source));
        let new = dragged.or(hit.filter(|&id| is_splitter(id)));
        let old = rt.splitter_hover;
        rt.splitter_hover = new;
        (old, new)
    });
    if old == new {
        return false;
    }
    let dragging = runtime.with(|rt| rt.borrow().drag_pointer.is_some());
    for id in [old, new].into_iter().flatten() {
        // A drag repaints its own guide; leave its paint alone.
        if !(dragging && Some(id) == new) {
            emit_splitter(runtime, scene, id, None);
        }
    }
    true
}

/// The distance a splitter's guide moves for a drag of `delta`, inside its
/// range. `None` when `id` is no splitter.
pub(crate) fn splitter_offset(runtime: &Runtime, id: WidgetId, delta: Point) -> Option<f32> {
    runtime.with(|rt| {
        let rt = rt.borrow();
        let state = rt.handlers.get(id)?.splitter.as_ref()?;
        let moved = if state.vertical { delta.x } else { delta.y };
        Some(moved.clamp(-state.range.0, state.range.1).round())
    })
}

/// The cursor over a splitter, `None` over anything else.
pub(crate) fn splitter_cursor(runtime: &Runtime, id: WidgetId) -> Option<CursorIcon> {
    runtime.with(|rt| {
        let rt = rt.borrow();
        let state = rt.handlers.get(id)?.splitter.as_ref()?;
        Some(if state.vertical {
            CursorIcon::ColResize
        } else {
            CursorIcon::RowResize
        })
    })
}

/// Ends a splitter's drag: the guide goes and `on_resize` hears the distance.
pub(crate) fn release_splitter(runtime: &Runtime, scene: &mut Scene, id: WidgetId, offset: f32) {
    emit_splitter(runtime, scene, id, None);
    move_splitter(runtime, scene, id, offset);
}

/// Whether splitter `id` stands between panes side by side, so Left and
/// Right move it; `None` when `id` is no splitter.
pub(crate) fn splitter_is_vertical(runtime: &Runtime, id: WidgetId) -> Option<bool> {
    runtime.with(|rt| Some(rt.borrow().handlers.get(id)?.splitter.as_ref()?.vertical))
}

/// Moves splitter `id` from the keyboard or an accessibility action: a
/// step is [`SPLITTER_STEP`] on (right or down), and the ends are the ends
/// of its range. `None` when `id` is no splitter; else whether it moved.
pub(crate) fn adjust_splitter(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    adjust: crate::widgets::Adjust,
) -> Option<bool> {
    let (back, on) =
        runtime.with(|rt| Some(rt.borrow().handlers.get(id)?.splitter.as_ref()?.range))?;
    let offset = match adjust {
        crate::widgets::Adjust::Steps(n) => (SPLITTER_STEP * n as f32).clamp(-back, on),
        crate::widgets::Adjust::ToMin => -back,
        crate::widgets::Adjust::ToMax => on,
    };
    Some(move_splitter(runtime, scene, id, offset))
}

/// The accessible value of a splitter with `range` left to move: where the
/// line sits in the whole range, in percent.
fn splitter_value(range: (f32, f32)) -> String {
    let whole = range.0 + range.1;
    let percent = if whole > 0.0 {
        range.0 / whole * 100.0
    } else {
        50.0
    };
    format!("{}%", percent.round())
}

/// Moves splitter `id` `offset` on (back when negative): `on_resize` hears
/// the distance, and the range left to move and the accessible value follow
/// the line, so a second move before the owner builds the splitter again
/// stays inside the first range. Returns whether it moved.
fn move_splitter(runtime: &Runtime, scene: &mut Scene, id: WidgetId, offset: f32) -> bool {
    if offset == 0.0 {
        return false;
    }
    let taken = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let state = rt.handlers.get_mut(id)?.splitter.as_mut()?;
        state.range = (state.range.0 + offset, (state.range.1 - offset).max(0.0));
        Some((state.on_resize.take(), state.range))
    });
    let Some((callback, range)) = taken else {
        return false;
    };
    scene.a11y_mut(id).value = Some(splitter_value(range));
    scene.mark_dirty(id, DirtyFlags::A11Y);
    if let Some(mut callback) = callback {
        callback(offset);
        runtime.with(|rt| {
            if let Some(state) = rt
                .borrow_mut()
                .handlers
                .get_mut(id)
                .and_then(|handlers| handlers.splitter.as_mut())
            {
                state.on_resize = Some(callback);
            }
        });
    }
    true
}

impl View for Splitter {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let this = *self;
        let id = ctx.scene.insert(WidgetKind::Icon, parent);
        {
            // A separator that moves (WAI-ARIA window splitter): focusable,
            // valued, and moved by arrows and Increment / Decrement.
            let semantics = ctx.scene.a11y_mut(id);
            semantics.role = Role::Splitter.as_u16();
            semantics.name = Some(this.name.into_owned());
            semantics.value = Some(splitter_value(this.state.range));
            let mut actions = ActionFlags::default();
            actions.insert(ActionFlags::FOCUS);
            actions.insert(ActionFlags::INCREMENT);
            actions.insert(ActionFlags::DECREMENT);
            semantics.actions = actions.0;
        }
        let size = this.size;
        ctx.layout.set_measure(id, Box::new(move |_available| size));
        let (vertical, thickness, color, grip) = (
            this.state.vertical,
            this.state.line,
            this.state.color,
            this.state.grip,
        );
        with_handlers(&ctx.runtime, id, |handlers| {
            // A drag source, so a press past the threshold captures the pointer.
            handlers.drag_start = Some(Box::new(|| {}));
            handlers.splitter = Some(this.state);
        });
        // Before layout the line sits at the box's own origin; layout moves it
        // by that origin, so the line keeps its place in the middle of the box.
        let paint = ctx.scene.paint_mut(id);
        push_splitter_line(
            &mut paint.primitives,
            Rect::new(0.0, 0.0, size.width, size.height),
            vertical,
            thickness,
            color,
            grip,
            0.0,
        );
        paint.origin = Some(Point { x: 0.0, y: 0.0 });
        id
    }
}

/// Visual emphasis for a [`Button`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonAppearance {
    /// The ordinary high-emphasis accent-filled button.
    #[default]
    Solid,
    /// A transparent, text-colored action suitable for toolbars and tab rows.
    Ghost,
    /// A medium-emphasis action: the surface color inside a one-pixel
    /// outline, with text-colored label. Sits beside a [`Solid`](Self::Solid)
    /// primary action or stands alone in forms and lists.
    Outline,
    /// Bold label on no background with no padding or frame, so the text sits
    /// flush with the text around it. For a name that opens something.
    Link,
}

/// A push button (SOUL §8.1). Carries `Role::Button`; its `on_click` is the same
/// handler an inbound AccessKit `Click` action fires (SOUL §6.3).
pub struct Button {
    pub(crate) label: Cow<'static, str>,
    pub(crate) on_click: Option<ClickHandler>,
    pub(crate) on_drag_start: Option<ClickHandler>,
    pub(crate) on_drag_end: Option<Box<dyn FnMut(bool) + 'static>>,
    pub(crate) on_drop: Option<ClickHandler>,
    pub(crate) accepts_drop: Option<Box<dyn Fn() -> bool + 'static>>,
    pub(crate) disabled: bool,
    pub(crate) width: Option<f32>,
    pub(crate) height: Option<f32>,
    pub(crate) appearance: ButtonAppearance,
    pub(crate) show_label: bool,
    pub(crate) tooltip: Option<Cow<'static, str>>,
    pub(crate) tooltip_side: crate::widgets::TooltipSide,
    pub(crate) tooltip_gap: f32,
    pub(crate) side_pad: Option<f32>,
    pub(crate) text_size: Option<f32>,
    pub(crate) display: Option<Cow<'static, str>>,
    pub(crate) menu: Option<crate::widgets::ContextMenu>,
    pub(crate) submit: bool,
    pub(crate) selected: bool,
}

impl Button {
    /// A button with a static label.
    pub fn new(label: impl Into<Cow<'static, str>>) -> Button {
        Button {
            label: label.into(),
            on_click: None,
            on_drag_start: None,
            on_drag_end: None,
            on_drop: None,
            accepts_drop: None,
            disabled: false,
            width: None,
            height: None,
            appearance: ButtonAppearance::Solid,
            show_label: true,
            tooltip: None,
            tooltip_side: crate::widgets::TooltipSide::Above,
            tooltip_gap: 0.0,
            side_pad: None,
            text_size: None,
            display: None,
            menu: None,
            submit: false,
            selected: false,
        }
    }

    /// Marks the button as the selected entry of its group (`StateFlags::SELECTED`): the
    /// open place in a rail of buttons, say. Tab enters a [`List`](crate::widgets::List)
    /// of buttons at its selected one. It changes no paint; the app draws the selection.
    pub fn selected(mut self, selected: bool) -> Button {
        self.selected = selected;
        self
    }

    /// Makes this a submit button: activating it by pointer, Enter or Space, or
    /// an AccessKit `Click`, submits the nearest enclosing [`Form`]. An
    /// `on_click` handler, if any, runs first. Outside a form it does nothing
    /// beyond that handler.
    pub fn submit(mut self) -> Button {
        self.submit = true;
        self
    }

    /// Opens `menu` under the button when it is clicked, by pointer or
    /// keyboard, in place of an `on_click` handler.
    pub fn menu(mut self, menu: crate::widgets::ContextMenu) -> Button {
        self.menu = Some(menu);
        self
    }

    /// Paints `text` instead of the label, such as a `+` glyph. The label stays
    /// the accessible name.
    pub fn display(mut self, text: impl Into<Cow<'static, str>>) -> Button {
        self.display = Some(text.into());
        self
    }

    /// Sets the click handler (SOUL §6.3 — shared with the a11y action path).
    pub fn on_click(mut self, f: impl FnMut() + 'static) -> Button {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Makes this button a pointer drag source.
    pub fn on_drag_start(mut self, f: impl FnMut() + 'static) -> Button {
        self.on_drag_start = Some(Box::new(f));
        self
    }

    /// Runs after a real drag ends, with whether a drop target accepted it.
    pub fn on_drag_end(mut self, f: impl FnMut(bool) + 'static) -> Button {
        self.on_drag_end = Some(Box::new(f));
        self
    }

    /// Makes this button a drop target. It receives a visible preview ring while
    /// an active drag hovers it.
    pub fn on_drop(mut self, f: impl FnMut() + 'static) -> Button {
        self.on_drop = Some(Box::new(f));
        self
    }

    /// Asked while a drag hovers this drop target: false makes it no target
    /// for that drag, with no preview and no drop.
    pub fn accepts_drop(mut self, f: impl Fn() -> bool + 'static) -> Button {
        self.accepts_drop = Some(Box::new(f));
        self
    }

    /// Disables the button (reflected as `StateFlags::DISABLED`).
    pub fn disabled(mut self, disabled: bool) -> Button {
        self.disabled = disabled;
        self
    }

    /// Sets a minimum outer width for the button and centers its label within it.
    /// This is useful for keypads and toolbars whose controls form aligned columns.
    pub fn width(mut self, width: f32) -> Button {
        self.width = Some(width);
        self
    }

    /// Sets a minimum outer height for the button.
    pub fn height(mut self, height: f32) -> Button {
        self.height = Some(height);
        self
    }

    /// Selects the visual emphasis without changing button semantics or behavior.
    pub fn appearance(mut self, appearance: ButtonAppearance) -> Button {
        self.appearance = appearance;
        self
    }

    /// Hides the painted label while retaining it as the button's accessible
    /// name. Pair this with a decorative icon and an explicit compact size.
    pub fn icon_only(mut self) -> Button {
        self.show_label = false;
        self
    }

    /// Shows a short visual label while the pointer hovers the button. The
    /// button's ordinary label remains its screen-reader name; callers should use
    /// matching wording so sighted and non-sighted users receive the same name.
    pub fn tooltip(mut self, label: impl Into<Cow<'static, str>>) -> Button {
        self.tooltip = Some(label.into());
        self
    }

    /// Puts the tooltip on `side` of the button. The default is above it.
    pub fn tooltip_side(mut self, side: crate::widgets::TooltipSide) -> Button {
        self.tooltip_side = side;
        self
    }

    /// Moves the tooltip `extra` logical pixels further from the button than
    /// the usual gap. For a button in a bar whose tooltip should clear the
    /// whole bar, not only the button.
    pub fn tooltip_gap(mut self, extra: f32) -> Button {
        self.tooltip_gap = extra;
        self
    }

    /// Keeps at least `pad` logical pixels between the label and each side of
    /// the button, where the theme's density alone would give less. A button
    /// that shows no label, and a link, ignore it.
    pub fn side_pad(mut self, pad: f32) -> Button {
        self.side_pad = (pad.is_finite() && pad > 0.0).then_some(pad);
        self
    }

    /// Overrides the label font size (logical points before DPI scaling).
    /// Defaults to the widget crate's standard button label size.
    pub fn text_size(mut self, size: f32) -> Button {
        self.text_size = Some(size);
        self
    }

    pub fn role(&self) -> Role {
        Role::Button
    }
    pub fn kind(&self) -> WidgetKind {
        WidgetKind::Button
    }
    /// `true` once a handler has been attached.
    pub fn has_handler(&self) -> bool {
        self.on_click.is_some()
    }
}

impl View for Button {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let this = *self;
        let id = ctx.scene.insert(WidgetKind::Button, parent);
        ctx.runtime.with(|rt| {
            rt.borrow_mut()
                .button_appearances
                .insert(id, this.appearance);
        });
        // Shape the label once → background SolidRect + real glyph quads, and the
        // glyph-exact label size that drives the intrinsic measure (SOUL §8.1).
        let shown: &str = this.display.as_deref().unwrap_or(&this.label);
        let ts = emit_button_paint(
            &ctx.runtime,
            ctx.scene,
            ctx.text,
            ctx.atlas,
            id,
            shown,
            this.show_label,
            this.disabled,
            this.width,
            this.height,
            this.appearance,
            this.text_size,
            ctx.scale,
        );
        // The side padding is a least width: the label is centered, so a wider
        // button has the room on both sides of it.
        let padded = match this.side_pad {
            Some(pad) if this.show_label && this.appearance != ButtonAppearance::Link => {
                Some(ts.width + 2.0 * pad)
            }
            _ => None,
        };
        let width = match (this.width, padded) {
            (Some(width), Some(padded)) => Some(width.max(padded)),
            (width, padded) => width.or(padded),
        };
        let ts = if width == this.width {
            ts
        } else {
            emit_button_paint(
                &ctx.runtime,
                ctx.scene,
                ctx.text,
                ctx.atlas,
                id,
                shown,
                this.show_label,
                this.disabled,
                width,
                this.height,
                this.appearance,
                this.text_size,
                ctx.scale,
            )
        };
        {
            // Semantics declared at definition (SOUL §6.1): role + name + supported
            // actions + disabled state.
            let a = ctx.scene.a11y_mut(id);
            a.role = Role::Button.as_u16();
            a.name = Some(this.label.into_owned());
            let mut acts = ActionFlags::default();
            acts.insert(ActionFlags::CLICK);
            acts.insert(ActionFlags::FOCUS);
            if this.menu.is_some() {
                acts.insert(ActionFlags::SHOW_CONTEXT_MENU);
            }
            a.actions = acts.0;
            let mut st = StateFlags::default();
            if this.selected {
                st.insert(StateFlags::SELECTED);
            }
            if this.disabled {
                st.insert(StateFlags::DISABLED);
            }
            a.state = st.0;
        }
        // Shape tokens are baked here (theme reads are build-time, SOUL §8.1);
        // a theme change remounts, so the closure never goes stale.
        // An icon-only button paints no label, so the hidden label's size
        // never stretches the explicit size it was given: a 20 px toolbar
        // button stays 20 px instead of growing to the label's line height.
        let ts = if this.show_label {
            ts
        } else {
            Size {
                width: if width.is_some() { 0.0 } else { ts.width },
                height: if this.height.is_some() {
                    0.0
                } else {
                    ts.height
                },
            }
        };
        let intrinsic =
            sized_button_intrinsic(&ctx.runtime, id, ts, width, this.height, this.appearance);
        if let Some(menu) = this.menu {
            crate::widgets::context_menu::register_context_menu(&ctx.runtime, id, menu);
            crate::widgets::context_menu::register_context_menu_trigger(&ctx.runtime, id, id);
        }
        if let Some(tooltip) = this.tooltip {
            register_hover_tooltip(
                &ctx.runtime,
                ctx.scene,
                ctx.text,
                ctx.atlas,
                id,
                &tooltip,
                intrinsic,
                ctx.scale,
            );
            crate::widgets::set_tooltip_side(&ctx.runtime, id, this.tooltip_side);
            crate::widgets::set_tooltip_gap(&ctx.runtime, id, this.tooltip_gap);
            crate::widgets::elevate_tooltip_host(ctx.scene, id);
        }
        ctx.layout.set_fixed_measure(id, intrinsic);
        // Store the handler under this node's id — the same key the ActionRequest
        // router resolves, so pointer and a11y `Click` converge (SOUL §6.3).
        if let Some(cb) = this.on_click {
            with_handlers(&ctx.runtime, id, |h| h.click = Some(cb));
        }
        if this.submit {
            with_handlers(&ctx.runtime, id, |h| h.submits_form = true);
        }
        if this.on_drag_start.is_some() || this.on_drag_end.is_some() || this.on_drop.is_some() {
            with_handlers(&ctx.runtime, id, |handlers| {
                handlers.drag_start = this.on_drag_start;
                handlers.drag_end = this.on_drag_end;
                handlers.drop = this.on_drop;
                handlers.dock_accepts =
                    this.accepts_drop
                        .map(|accepts| -> Box<dyn Fn(DockPosition) -> bool> {
                            Box::new(move |_| accepts())
                        });
            });
        }
        id
    }
}

/// A toggle checkbox (SOUL §8.1). `Role::CheckBox`, `StateFlags::CHECKED`.
pub struct Checkbox {
    pub(crate) checked: bool,
    pub(crate) name: Option<Cow<'static, str>>,
    pub(crate) on_toggle: Option<Box<dyn FnMut(bool) + 'static>>,
    pub(crate) required: bool,
}

impl Checkbox {
    pub fn new(checked: bool) -> Checkbox {
        Checkbox {
            checked,
            name: None,
            on_toggle: None,
            required: false,
        }
    }
    /// Requires the box to be checked before its [`Form`] can be submitted.
    pub fn required(mut self, required: bool) -> Checkbox {
        self.required = required;
        self
    }
    /// Gives the checkbox an accessible name.
    pub fn name(mut self, name: impl Into<Cow<'static, str>>) -> Checkbox {
        self.name = Some(name.into());
        self
    }
    pub fn on_toggle(mut self, f: impl FnMut(bool) + 'static) -> Checkbox {
        self.on_toggle = Some(Box::new(f));
        self
    }
    pub fn role(&self) -> Role {
        Role::CheckBox
    }
    pub fn kind(&self) -> WidgetKind {
        WidgetKind::Checkbox
    }
}

impl View for Checkbox {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let this = *self;
        let id = ctx.scene.insert(WidgetKind::Checkbox, parent);
        {
            let a = ctx.scene.a11y_mut(id);
            a.role = Role::CheckBox.as_u16();
            a.name = this.name.map(Cow::into_owned);
            let mut acts = ActionFlags::default();
            acts.insert(ActionFlags::CLICK);
            acts.insert(ActionFlags::FOCUS);
            a.actions = acts.0;
            let mut st = StateFlags::default();
            if this.checked {
                st.insert(StateFlags::CHECKED);
            }
            if this.required {
                st.insert(StateFlags::REQUIRED);
            }
            a.state = st.0;
        }
        note_authored(&ctx.runtime, id, u64::from(this.checked));
        emit_checkbox_paint(&ctx.runtime, ctx.scene, id, this.checked);
        let intrinsic = checkbox_intrinsic(&ctx.runtime, id);
        ctx.layout.set_fixed_measure(id, intrinsic);
        if let Some(t) = this.on_toggle {
            with_handlers(&ctx.runtime, id, |h| h.toggle = Some(t));
        }
        id
    }
}

/// A value slider (SOUL §8.1). `Role::Slider` with min/max/now + Increment/Decrement.
pub struct Slider {
    pub(crate) value: f32,
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) step: Option<f32>,
    pub(crate) name: Option<Cow<'static, str>>,
    pub(crate) disabled: bool,
    pub(crate) fill: bool,
    pub(crate) on_change: Option<Box<dyn FnMut(f32) + 'static>>,
}

impl Slider {
    pub fn new(value: f32, min: f32, max: f32) -> Slider {
        Slider {
            value,
            min,
            max,
            step: None,
            name: None,
            disabled: false,
            fill: false,
            on_change: None,
        }
    }
    /// Makes the track as wide as the width it is given, never narrower than its
    /// classic width: a slider in a row of a form runs on to the value after it.
    pub fn fill(mut self) -> Slider {
        self.fill = true;
        self
    }
    /// Sets the value increment used by arrows, assistive actions, and pointer
    /// snapping. Invalid/non-positive values fall back to 1% of the range.
    pub fn step(mut self, step: f32) -> Slider {
        self.step = Some(step);
        self
    }
    /// Gives the range input an accessible name.
    pub fn name(mut self, name: impl Into<Cow<'static, str>>) -> Slider {
        self.name = Some(name.into());
        self
    }
    /// Makes the slider inert and exposes the disabled semantic state.
    pub fn disabled(mut self, disabled: bool) -> Slider {
        self.disabled = disabled;
        self
    }
    pub fn on_change(mut self, f: impl FnMut(f32) + 'static) -> Slider {
        self.on_change = Some(Box::new(f));
        self
    }
    pub fn role(&self) -> Role {
        Role::Slider
    }
    pub fn kind(&self) -> WidgetKind {
        WidgetKind::Slider
    }
}

impl View for Slider {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let this = *self;
        let id = ctx.scene.insert(WidgetKind::Slider, parent);
        let min = if this.min.is_finite() { this.min } else { 0.0 };
        let max = if this.max.is_finite() && this.max > min {
            this.max
        } else {
            min
        };
        let default_step = ((max - min) * SLIDER_STEP_FRACTION).max(f32::EPSILON);
        let step = this
            .step
            .filter(|step| step.is_finite() && *step > 0.0)
            .unwrap_or(default_step);
        let value = if this.value.is_finite() {
            this.value
        } else {
            min
        };
        let now = quantize_slider(value, min, max, step);
        {
            let a = ctx.scene.a11y_mut(id);
            a.role = Role::Slider.as_u16();
            a.name = this.name.map(Cow::into_owned);
            a.value = Some(format_slider_value(now));
            if this.disabled {
                let mut state = StateFlags::default();
                state.insert(StateFlags::DISABLED);
                a.state = state.0;
            } else {
                let mut acts = ActionFlags::default();
                acts.insert(ActionFlags::SET_VALUE);
                acts.insert(ActionFlags::INCREMENT);
                acts.insert(ActionFlags::DECREMENT);
                acts.insert(ActionFlags::FOCUS);
                a.actions = acts.0;
            }
        }
        // Retained range state — what a keyboard arrow / AccessKit Increment
        // adjusts through [`dispatch_adjust`] (SOUL §6.3).
        ctx.runtime.with(|rt| {
            rt.borrow_mut().sliders.insert(
                id,
                SliderState {
                    value: now,
                    min,
                    max,
                    step,
                },
            );
        });
        note_authored(&ctx.runtime, id, u64::from(now.to_bits()));
        // Track surface + filled portion up to `now` (SOUL §8.1).
        let frac = if max > min {
            ((now - min) / (max - min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        emit_slider_paint(&ctx.runtime, ctx.scene, id, frac, this.disabled);
        let intrinsic = slider_intrinsic(&ctx.runtime, id);
        let fill = this.fill;
        ctx.layout.set_measure(
            id,
            Box::new(move |avail| Size {
                width: if fill && avail.width.is_finite() {
                    avail.width.max(intrinsic.width)
                } else {
                    intrinsic.width
                },
                height: intrinsic.height,
            }),
        );
        if let Some(c) = this.on_change {
            with_handlers(&ctx.runtime, id, |h| h.change = Some(c));
        }
        id
    }
}

/// A single-line text input (SOUL §8.1). `Role::TextInput`; IME composition surfaces
/// into the retained text node (SOUL §6.3). A label rests in the empty field like a
/// placeholder, then floats upward when the field is focused or contains a value.
pub struct TextInput {
    pub(crate) value: String,
    pub(crate) placeholder: Cow<'static, str>,
    pub(crate) on_input: Option<InputHandler>,
    pub(crate) on_submit: Option<ClickHandler>,
    pub(crate) context_menu: Option<ContextMenu>,
    pub(crate) width: Option<f32>,
    pub(crate) password: bool,
    pub(crate) text_size: Option<f32>,
    pub(crate) hint: bool,
    pub(crate) min_height: f32,
    pub(crate) required: bool,
    pub(crate) invalid: bool,
}

impl TextInput {
    pub fn new(value: impl Into<String>) -> TextInput {
        TextInput {
            value: value.into(),
            placeholder: Cow::Borrowed(""),
            on_input: None,
            on_submit: None,
            context_menu: None,
            width: None,
            password: false,
            text_size: None,
            hint: false,
            min_height: 0.0,
            required: false,
            invalid: false,
        }
    }
    /// Marks the field as holding a value the app rejected: its outline takes
    /// the theme's invalid color and assistive technology hears "invalid".
    /// The focus ring still shows around it while the field has focus. The
    /// mark goes when the user changes the value, as a [`Form`]'s own mark
    /// does.
    pub fn invalid(mut self, invalid: bool) -> TextInput {
        self.invalid = invalid;
        self
    }
    /// Requires a value before the enclosing [`Form`] can be submitted. A submit
    /// with this field empty marks it invalid and focuses it.
    pub fn required(mut self, required: bool) -> TextInput {
        self.required = required;
        self
    }
    /// Sets the least height of the field, so it lines up with buttons
    /// beside it. A hint and the value center in the taller field.
    pub fn height(mut self, height: f32) -> TextInput {
        self.min_height = if height.is_finite() {
            height.max(0.0)
        } else {
            0.0
        };
        self
    }
    /// Sets a plain hint instead of a floating label. The hint rests in the
    /// empty field and disappears once the value is not empty, so the field
    /// keeps one line of height. It is still the accessible name.
    pub fn hint(mut self, hint: impl Into<Cow<'static, str>>) -> TextInput {
        self.placeholder = hint.into();
        self.hint = true;
        self
    }
    /// Sets the logical size of the value; the floating label scales with it,
    /// and so does the field's height. The default is the button text size.
    pub fn text_size(mut self, size: f32) -> TextInput {
        self.text_size = (size.is_finite() && size > 0.0).then_some(size);
        self
    }
    /// Sets the Material-style floating label.
    ///
    /// Retained as the original `placeholder` spelling for API compatibility:
    /// unlike a disposable hint, this text remains visible after entry begins.
    pub fn placeholder(mut self, p: impl Into<Cow<'static, str>>) -> TextInput {
        self.placeholder = p.into();
        self
    }
    /// Sets the Material-style floating label.
    pub fn label(self, label: impl Into<Cow<'static, str>>) -> TextInput {
        self.placeholder(label)
    }
    pub fn on_input(mut self, f: impl FnMut(&str) + 'static) -> TextInput {
        self.on_input = Some(Box::new(f));
        self
    }
    /// Runs `f` when Enter is pressed while the field has focus, the way a
    /// browser submits a one-field form. Without it Enter submits the enclosing
    /// [`Form`], if there is one, and otherwise does nothing.
    pub fn on_submit(mut self, f: impl FnMut() + 'static) -> TextInput {
        self.on_submit = Some(Box::new(f));
        self
    }
    /// Sets the painted width of the field, at least the field's minimum. A
    /// label longer than the field is cut with an ellipsis; the full label
    /// stays the accessible name.
    pub fn width(mut self, width: f32) -> TextInput {
        self.width = width.is_finite().then_some(width.max(0.0));
        self
    }
    /// Replaces the standard Cut/Copy/Paste/Select All context menu.
    pub fn context_menu(mut self, menu: ContextMenu) -> TextInput {
        self.context_menu = Some(menu);
        self
    }
    /// Appends one command to the standard text-editing context menu.
    pub fn context_menu_item(mut self, item: ContextMenuItem) -> TextInput {
        self.context_menu
            .get_or_insert_with(ContextMenu::default_text)
            .push(item);
        self
    }
    pub fn role(&self) -> Role {
        Role::TextInput
    }
    pub fn kind(&self) -> WidgetKind {
        WidgetKind::TextInput
    }
}

impl View for TextInput {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let this = *self;
        let id = ctx.scene.insert(WidgetKind::TextInput, parent);
        let placeholder: String = this.placeholder.into_owned();
        let context_menu = this.context_menu.unwrap_or_else(ContextMenu::default_text);
        {
            let a = ctx.scene.a11y_mut(id);
            a.role = if this.password {
                Role::PasswordInput.as_u16()
            } else {
                Role::TextInput.as_u16()
            };
            a.value = Some(if this.password {
                text_edit::obscured_value(&this.value)
            } else {
                this.value.clone()
            });
            // The persistent floating label is the accessible name (SOUL §6.1).
            if !placeholder.is_empty() {
                a.name = Some(placeholder.clone());
            }
            let mut acts = ActionFlags::default();
            acts.insert(ActionFlags::FOCUS);
            acts.insert(ActionFlags::SET_VALUE);
            if !context_menu.is_empty() {
                acts.insert(ActionFlags::SHOW_CONTEXT_MENU);
            }
            a.actions = acts.0;
            let mut state = StateFlags::default();
            if this.required {
                state.insert(StateFlags::REQUIRED);
            }
            if this.invalid {
                state.insert(StateFlags::INVALID);
            }
            if this.required || this.invalid {
                a.state = state.0;
            }
        }
        // Retained edit state (value + caret/anchor) — the paint emission below and
        // the focus/keyboard/pointer dispatches all read it (SOUL §6.3).
        text_edit::register_edit_state(
            &ctx.runtime,
            id,
            this.value.clone(),
            placeholder,
            this.text_size.unwrap_or(BUTTON_TEXT_SIZE),
            ctx.scale,
            this.width,
            this.password,
            this.hint,
        );
        note_authored(&ctx.runtime, id, text_bits(&this.value));
        text_edit::set_min_height(&ctx.runtime, id, this.min_height);
        context_menu::register_context_menu(&ctx.runtime, id, context_menu);
        let intrinsic =
            text_edit::emit_text_input_paint(&ctx.runtime, ctx.scene, ctx.text, ctx.atlas, id);
        ctx.layout.set_fixed_measure(id, intrinsic);
        if let Some(i) = this.on_input {
            with_handlers(&ctx.runtime, id, |h| h.input = Some(i));
        }
        if let Some(s) = this.on_submit {
            with_handlers(&ctx.runtime, id, |h| h.submit = Some(s));
        }
        id
    }
}

/// A protected single-line input. It shares [`TextInput`]'s editing behavior,
/// while rendering bullets and exposing `Role::PasswordInput` to assistive
/// technology. Editing and [`PasswordInput::on_input`] retain the real value.
pub struct PasswordInput(TextInput);

impl PasswordInput {
    pub fn new(value: impl Into<String>) -> PasswordInput {
        let mut input = TextInput::new(value);
        input.password = true;
        PasswordInput(input)
    }
    pub fn placeholder(mut self, placeholder: impl Into<Cow<'static, str>>) -> PasswordInput {
        self.0.placeholder = placeholder.into();
        self
    }
    pub fn label(self, label: impl Into<Cow<'static, str>>) -> PasswordInput {
        self.placeholder(label)
    }
    /// Shows `hint` only while the field is empty, one line high, as
    /// [`TextInput::hint`] does.
    pub fn hint(self, hint: impl Into<Cow<'static, str>>) -> PasswordInput {
        PasswordInput(self.0.hint(hint))
    }
    /// Sets the least height of the field, as [`TextInput::height`] does.
    pub fn height(self, height: f32) -> PasswordInput {
        PasswordInput(self.0.height(height))
    }
    pub fn on_input(mut self, f: impl FnMut(&str) + 'static) -> PasswordInput {
        self.0.on_input = Some(Box::new(f));
        self
    }
    /// Marks the field as holding a rejected value, as [`TextInput::invalid`]
    /// does.
    pub fn invalid(mut self, invalid: bool) -> PasswordInput {
        self.0.invalid = invalid;
        self
    }
    /// Requires a value before the enclosing [`Form`] can be submitted, as
    /// [`TextInput::required`] does.
    pub fn required(mut self, required: bool) -> PasswordInput {
        self.0.required = required;
        self
    }
    /// Runs `f` when Enter is pressed in the field, as [`TextInput::on_submit`] does.
    pub fn on_submit(self, f: impl FnMut() + 'static) -> PasswordInput {
        PasswordInput(self.0.on_submit(f))
    }
    /// Sets the logical size of the value, as [`TextInput::text_size`] does.
    pub fn text_size(self, size: f32) -> PasswordInput {
        PasswordInput(self.0.text_size(size))
    }
    pub fn width(mut self, width: f32) -> PasswordInput {
        self.0.width = width.is_finite().then_some(width.max(0.0));
        self
    }
    pub fn context_menu(mut self, menu: ContextMenu) -> PasswordInput {
        self.0.context_menu = Some(menu);
        self
    }
    pub fn context_menu_item(mut self, item: ContextMenuItem) -> PasswordInput {
        self.0
            .context_menu
            .get_or_insert_with(ContextMenu::default_text)
            .push(item);
        self
    }
    pub fn role(&self) -> Role {
        Role::PasswordInput
    }
    pub fn kind(&self) -> WidgetKind {
        WidgetKind::TextInput
    }
}

impl View for PasswordInput {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        Box::new(self.0).build(ctx, parent)
    }
}
