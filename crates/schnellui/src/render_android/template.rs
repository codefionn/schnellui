//! The [`TemplateRenderer`] that builds an [`AndroidNode`] tree.

use std::borrow::Cow;
#[cfg(feature = "render-android-svg")]
use std::cell::RefCell;
#[cfg(feature = "render-android-svg")]
use std::rc::Rc;

use schnellui::scene::Size;
use schnellui::template::{
    Align, ButtonAppearance, ButtonProps, CheckboxProps, ComponentKind, ComponentProps,
    ComponentRef, ContainerKind, ContainerProps, EdgeInsets, FlexChild, Justify, ResponsiveQuery,
    ResponsiveTarget, Role, SliderProps, SpotlightPlacement, SpotlightProps, SpotlightStyle, TemplateRenderer,
    TextAlign, TextContent, TextInputProps, TextProps, WrapMode,
};

use super::ops::{kind, prop, THEME_DARK, THEME_LIGHT};
use super::renderer::Viewport;
#[cfg(feature = "render-android-svg")]
use super::svg::SvgCache;
use super::tree::{AndroidNode, OptionMarker, QueryTarget};

/// Renders templates into an [`AndroidNode`] tree.
pub struct AndroidTemplate {
    viewport: Viewport,
    /// The theme's spotlight tokens. The host draws a token left open from its
    /// own light or dark theme.
    pub(crate) spotlight_theme: SpotlightStyle,
    #[cfg(feature = "render-android-svg")]
    svg: Rc<RefCell<SvgCache>>,
}

impl AndroidTemplate {
    pub fn new(viewport: Viewport) -> Self {
        Self {
            viewport,
            spotlight_theme: SpotlightStyle::AUTO,
            #[cfg(feature = "render-android-svg")]
            svg: Rc::default(),
        }
    }

    /// Shares an SVG cache between renders, so a source is rasterised once.
    #[cfg(feature = "render-android-svg")]
    pub(crate) fn with_cache(viewport: Viewport, svg: Rc<RefCell<SvgCache>>) -> Self {
        Self {
            viewport,
            spotlight_theme: SpotlightStyle::AUTO,
            svg,
        }
    }
}

/// 16 dp per em, as the doc says.
fn query_bound(node: &mut AndroidNode, prop: u8, length: Option<schnellui::template::Length>) {
    if let Some(length) = length {
        let px = length.to_px();
        if px.is_finite() {
            node.f32(prop, px);
        }
    }
}

fn justify_code(justify: Justify) -> i32 {
    match justify {
        Justify::Start => 0,
        Justify::Center => 1,
        Justify::End => 2,
        Justify::SpaceBetween => 3,
        Justify::SpaceAround => 4,
        Justify::SpaceEvenly => 5,
    }
}

fn align_code(align: Align) -> i32 {
    match align {
        Align::Start => 0,
        Align::Center => 1,
        Align::End => 2,
        Align::Stretch => 3,
    }
}

fn container_kind(kind: ContainerKind) -> u8 {
    match kind {
        ContainerKind::Row => kind::ROW,
        ContainerKind::Column => kind::COLUMN,
        ContainerKind::Stack => kind::STACK,
        ContainerKind::Scroll => kind::SCROLL,
    }
}

fn labelled(node: &mut AndroidNode, label: &str) {
    if !label.is_empty() {
        node.str(prop::A11Y_LABEL, label);
    }
}

/// Moves the key of `child` to a wrapper, so the wrapper is what its siblings match.
fn wrap_in_stack(mut child: AndroidNode) -> AndroidNode {
    let mut wrapper = AndroidNode::new(kind::STACK);
    wrapper.key = child.key.take();
    wrapper.children.push(child);
    wrapper
}

fn apply_flex(node: &mut AndroidNode, props: &FlexChild) {
    node.opt_f32(prop::WIDTH, props.width);
    node.opt_f32(prop::HEIGHT, props.height);
    node.opt_f32(prop::MIN_WIDTH, props.min_width);
    node.opt_f32(prop::MIN_HEIGHT, props.min_height);
    node.opt_f32(prop::MAX_WIDTH, props.max_width);
    node.opt_f32(prop::MAX_HEIGHT, props.max_height);
    node.opt_f32(prop::GROW, props.grow);
    node.opt_f32(prop::BASIS, props.basis);
}

fn apply_insets(node: &mut AndroidNode, insets: EdgeInsets) {
    node.pad(insets.left, insets.top, insets.right, insets.bottom);
}

fn set_text(node: &mut AndroidNode, text: &str) {
    if !text.is_empty() {
        node.str(prop::TEXT, text);
    }
}

/// A colour as the host's packed `0xAARRGGBB` int.
fn argb(color: schnellui::scene::Color) -> i32 {
    i32::from_be_bytes([color.a, color.r, color.g, color.b])
}

impl AndroidTemplate {
    /// A Spotlight node, or an explainer Dialog (a spotlight with a dialog
    /// callout). Only what differs from the defaults is sent. Style tokens are
    /// the instance's over the theme's; a token neither sets is drawn by the host
    /// from its own theme.
    fn spotlight_node(
        &mut self,
        props: &mut ComponentProps,
        children: Vec<AndroidNode>,
    ) -> AndroidNode {
        let mut node = AndroidNode::new(kind::SPOTLIGHT);
        set_text(&mut node, &props.label);
        if !props.detail.is_empty() {
            node.str(prop::SPOT_MESSAGE, props.detail.clone().into_owned());
        }
        if let Some(spotlight) = props.spotlight {
            node.spotlight_target = Some(spotlight.target);
            let defaults = SpotlightProps::new(spotlight.target);
            match spotlight.placement {
                SpotlightPlacement::Auto => {}
                SpotlightPlacement::Above => node.i32(prop::SPOT_PLACEMENT, 1),
                SpotlightPlacement::Below => node.i32(prop::SPOT_PLACEMENT, 2),
                SpotlightPlacement::Start => node.i32(prop::SPOT_PLACEMENT, 3),
                SpotlightPlacement::End => node.i32(prop::SPOT_PLACEMENT, 4),
            }
            for (code, on) in [
                (prop::SPOT_DIM, spotlight.dim),
                (prop::SPOT_RING, spotlight.ring),
                (prop::SPOT_POINTER, spotlight.pointer),
            ] {
                if !on {
                    node.bool(code, false);
                }
            }
            if spotlight.modal {
                node.bool(prop::SPOT_MODAL, true);
            }
            if spotlight.dialog {
                node.bool(prop::SPOT_DIALOG, true);
            }
            if spotlight.padding != defaults.padding {
                node.f32(prop::SPOT_PADDING, spotlight.padding);
            }
            node.opt_f32(prop::SPOT_RADIUS, spotlight.radius);
            if spotlight.max_width != defaults.max_width {
                node.f32(prop::SPOT_MAX_WIDTH, spotlight.max_width);
            }
            let style = spotlight.style.over(self.spotlight_theme);
            for (code, color) in [
                (prop::SPOT_SCRIM, style.scrim),
                (prop::SPOT_RING_COLOR, style.ring),
                (prop::SPOT_SURFACE, style.callout_surface),
                (prop::SPOT_TEXT, style.callout_text),
                (prop::SPOT_BORDER, style.callout_border),
            ] {
                if let Some(color) = color {
                    node.i32(code, argb(color));
                }
            }
            for (code, value) in [
                (prop::SPOT_RING_WIDTH, style.ring_width),
                (prop::SPOT_CALLOUT_RADIUS, style.callout_radius),
                (prop::SPOT_CALLOUT_PADDING, style.callout_padding),
                (prop::SPOT_ARROW, style.arrow_size),
                (prop::SPOT_GAP, style.gap),
            ] {
                node.opt_f32(code, value);
            }
            if let Some(shadow) = style.callout_shadow {
                node.bool(prop::SPOT_SHADOW, shadow);
            }
            // Hole padding and radius from the theme, when this one sets none.
            if spotlight.padding == defaults.padding && spotlight.style.hole_padding.is_none() {
                node.opt_f32(prop::SPOT_PADDING, self.spotlight_theme.hole_padding);
            }
            if spotlight.radius.is_none() {
                node.opt_f32(prop::SPOT_RADIUS, self.spotlight_theme.hole_radius);
            }
        }
        if props.on_click.is_some() {
            node.bool(prop::SPOT_DISMISSIBLE, true);
        }
        node.children = children;
        node.handlers.dismiss = props.on_click.take();
        node
    }

    /// Puts a visible 14 sp label above `widget` when `label` is not empty.
    fn with_label(&mut self, label: &str, widget: AndroidNode) -> AndroidNode {
        if label.is_empty() {
            return widget;
        }
        let text = self.text(TextProps {
            content: TextContent::Static(label.to_owned().into()),
            size: 14.0,
            role: Role::Label,
            wrap: WrapMode::NoWrap,
            align: TextAlign::Start,
            ellipsis: false,
        });
        let mut column = AndroidNode::new(kind::COLUMN);
        column.children.push(text);
        column.children.push(widget);
        column
    }
}

impl TemplateRenderer for AndroidTemplate {
    type Node = AndroidNode;

    fn container(&mut self, props: ContainerProps, children: Vec<Self::Node>) -> Self::Node {
        let mut node = AndroidNode::new(container_kind(props.kind));
        node.children = children;
        node.opt_f32(prop::WIDTH, props.width);
        node.opt_f32(prop::HEIGHT, props.height);
        node.opt_f32(prop::MIN_WIDTH, props.min_width);
        node.opt_f32(prop::MIN_HEIGHT, props.min_height);
        if props.fill {
            node.bool(prop::FILL, true);
        }
        match props.kind {
            ContainerKind::Row | ContainerKind::Column => {
                if props.justify != Justify::Start {
                    node.i32(prop::JUSTIFY, justify_code(props.justify));
                }
                if props.align != Align::Start {
                    node.i32(prop::ALIGN, align_code(props.align));
                }
                if props.gap != 0.0 {
                    node.f32(prop::GAP, props.gap);
                }
                if props.wrap {
                    node.bool(prop::WRAP, true);
                }
            }
            ContainerKind::Stack => {
                if props.align != Align::Start {
                    node.i32(prop::ALIGN, align_code(props.align));
                }
            }
            ContainerKind::Scroll => {
                if props.scrollbar {
                    node.bool(prop::SCROLLBAR, true);
                }
            }
        }
        node
    }

    fn pad(&mut self, insets: EdgeInsets, child: Option<Self::Node>) -> Self::Node {
        let mut node = match child {
            Some(child) => wrap_in_stack(child),
            None => AndroidNode::new(kind::SPACER),
        };
        apply_insets(&mut node, insets);
        node
    }

    fn spacer(&mut self) -> Self::Node {
        let mut node = AndroidNode::new(kind::SPACER);
        node.f32(prop::GROW, 1.0);
        node
    }

    fn flex(&mut self, props: FlexChild, child: Option<Self::Node>) -> Self::Node {
        let mut node = match (child, props.padding) {
            (Some(child), Some(insets)) => {
                let mut wrapper = wrap_in_stack(child);
                apply_insets(&mut wrapper, insets);
                wrapper
            }
            (Some(child), None) => child,
            (None, padding) => {
                let mut spacer = AndroidNode::new(kind::SPACER);
                if let Some(insets) = padding {
                    apply_insets(&mut spacer, insets);
                }
                spacer
            }
        };
        apply_flex(&mut node, &props);
        node
    }

    fn responsive(&mut self, query: ResponsiveQuery, mut child: Self::Node) -> Self::Node {
        match query.target {
            ResponsiveTarget::Viewport => {
                let size = Size {
                    width: self.viewport.width,
                    height: self.viewport.height,
                };
                if !query.matches(size) {
                    child.bool(prop::VISIBLE, false);
                }
            }
            ResponsiveTarget::Parent | ResponsiveTarget::Component(_) => {
                child.query = Some(match query.target {
                    ResponsiveTarget::Component(reference) => QueryTarget::Component(reference),
                    _ => QueryTarget::Parent,
                });
                query_bound(&mut child, prop::SHOW_MIN_W, query.min_width);
                query_bound(&mut child, prop::SHOW_MAX_W, query.max_width);
                query_bound(&mut child, prop::SHOW_MIN_H, query.min_height);
                query_bound(&mut child, prop::SHOW_MAX_H, query.max_height);
            }
        }
        child
    }

    /// A node holds one reference. A later call replaces the earlier one.
    fn component_ref(&mut self, reference: ComponentRef, mut child: Self::Node) -> Self::Node {
        child.component_ref = Some(reference);
        child
    }

    /// Lifts the child over the spotlight dims: the host cuts it out of them.
    fn above_spotlight(&mut self, mut child: Self::Node) -> Self::Node {
        child.bool(prop::ABOVE_SPOTLIGHT, true);
        child
    }

    /// A node holds one key. A later call replaces the earlier one.
    fn keyed(&mut self, key: &str, mut child: Self::Node) -> Self::Node {
        child.key = Some(key.to_owned());
        child
    }

    fn text(&mut self, props: TextProps) -> Self::Node {
        let mut node = AndroidNode::new(kind::TEXT);
        let content = match props.content {
            TextContent::Static(text) => text.into_owned(),
            TextContent::Dynamic(mut producer) => producer(),
        };
        if !content.is_empty() {
            node.str(prop::TEXT, content);
        }
        node.f32(prop::TEXT_SIZE, props.size);
        if props.role != Role::Label {
            node.i32(prop::ROLE, props.role.as_u16() as i32);
        }
        match props.wrap {
            WrapMode::NoWrap => {}
            WrapMode::Word => node.i32(prop::TEXT_WRAP, 1),
            WrapMode::Anywhere => node.i32(prop::TEXT_WRAP, 2),
        }
        match props.align {
            TextAlign::Start => {}
            TextAlign::Center => node.i32(prop::TEXT_ALIGN, 1),
            TextAlign::End => node.i32(prop::TEXT_ALIGN, 2),
            TextAlign::Justify => node.i32(prop::TEXT_ALIGN, 3),
        }
        if props.ellipsis {
            node.bool(prop::ELLIPSIS, true);
        }
        node
    }

    fn button(&mut self, props: ButtonProps) -> Self::Node {
        let mut node = AndroidNode::new(kind::BUTTON);
        if !props.label.is_empty() {
            node.str(prop::TEXT, props.label.into_owned());
        }
        if props.disabled {
            node.bool(prop::ENABLED, false);
        }
        node.opt_f32(prop::WIDTH, props.width);
        node.opt_f32(prop::HEIGHT, props.height);
        if props.appearance == ButtonAppearance::Ghost {
            node.i32(prop::APPEARANCE, 1);
        }
        node.handlers.click = props.on_click;
        node
    }

    fn checkbox(&mut self, props: CheckboxProps) -> Self::Node {
        let mut node = AndroidNode::new(kind::CHECKBOX);
        node.bool(prop::CHECKED, props.checked);
        if let Some(name) = props.name {
            labelled(&mut node, &name);
        }
        node.handlers.toggle = props.on_toggle;
        node
    }

    fn slider(&mut self, props: SliderProps) -> Self::Node {
        let mut node = AndroidNode::new(kind::SLIDER);
        node.f32(prop::VALUE, props.value);
        node.f32(prop::MIN, props.min);
        node.f32(prop::MAX, props.max);
        node.opt_f32(prop::STEP, props.step);
        if let Some(name) = props.name {
            labelled(&mut node, &name);
        }
        if props.disabled {
            node.bool(prop::ENABLED, false);
        }
        node.handlers.change = props.on_change;
        node
    }

    fn text_input(&mut self, props: TextInputProps) -> Self::Node {
        let mut node = AndroidNode::new(kind::TEXT_INPUT);
        node.str(prop::TEXT, props.value);
        labelled(&mut node, &props.label);
        if props.password {
            node.bool(prop::PASSWORD, true);
        }
        node.handlers.input = props.on_input;
        node
    }

    fn component(&mut self, mut props: ComponentProps, children: Vec<Self::Node>) -> Self::Node {
        let mut node = match props.kind {
            ComponentKind::Row
            | ComponentKind::Column
            | ComponentKind::Stack
            | ComponentKind::Scroll => {
                let kind = match props.kind {
                    ComponentKind::Row => ContainerKind::Row,
                    ComponentKind::Column => ContainerKind::Column,
                    ComponentKind::Stack => ContainerKind::Stack,
                    _ => ContainerKind::Scroll,
                };
                let mut container = ContainerProps::new(kind);
                container.width = props.width;
                container.height = props.height;
                self.container(container, children)
            }
            ComponentKind::Text => {
                let text = if props.label.is_empty() {
                    props.value.clone()
                } else {
                    props.label.clone().into_owned()
                };
                let mut node = self.text(TextProps {
                    content: TextContent::Static(text.into()),
                    size: 16.0,
                    role: Role::Label,
                    wrap: WrapMode::NoWrap,
                    align: TextAlign::Start,
                    ellipsis: false,
                });
                node.opt_f32(prop::WIDTH, props.width);
                node.opt_f32(prop::HEIGHT, props.height);
                node
            }
            ComponentKind::Button => self.button(ButtonProps {
                label: props.label.clone(),
                disabled: props.disabled,
                width: props.width,
                height: props.height,
                appearance: ButtonAppearance::Solid,
                on_click: props.on_click,
            }),
            ComponentKind::Checkbox => {
                let name = (!props.label.is_empty()).then(|| props.label.clone());
                self.checkbox(CheckboxProps {
                    checked: props.checked,
                    name,
                    on_toggle: props.on_toggle,
                })
            }
            ComponentKind::Slider => {
                let name = (!props.label.is_empty()).then(|| props.label.clone());
                self.slider(SliderProps {
                    value: props.number,
                    min: props.min,
                    max: props.max,
                    step: None,
                    name,
                    disabled: props.disabled,
                    on_change: props.on_change,
                })
            }
            ComponentKind::TextInput => self.text_input(TextInputProps {
                value: props.value.clone(),
                label: props.label.clone(),
                on_input: props.on_input,
                password: false,
            }),
            ComponentKind::Spacer => self.spacer(),
            ComponentKind::Switch => {
                let mut node = AndroidNode::new(kind::SWITCH);
                set_text(&mut node, &props.label);
                node.bool(prop::CHECKED, props.checked);
                node.handlers.toggle = props.on_toggle;
                node
            }
            ComponentKind::Radio => {
                let mut node = AndroidNode::new(kind::RADIO);
                set_text(&mut node, &props.label);
                node.bool(prop::CHECKED, props.selected || props.checked);
                node.handlers.click = props.on_click;
                node
            }
            ComponentKind::Dropdown => {
                let mut node = AndroidNode::new(kind::DROPDOWN);
                let mut labels: Vec<String> = Vec::new();
                let mut values: Vec<String> = Vec::new();
                let mut selected = None;
                for item in &props.items {
                    labels.push(item.clone().into_owned());
                    values.push(item.clone().into_owned());
                }
                for child in children {
                    if let Some(option) = child.option {
                        if option.selected && selected.is_none() {
                            selected = Some(labels.len());
                        }
                        labels.push(option.label);
                        values.push(option.value);
                    }
                }
                if selected.is_none() && !props.value.is_empty() {
                    selected = values.iter().position(|v| *v == props.value);
                }
                if !labels.is_empty() {
                    node.str(prop::ITEMS, labels.join("\u{1f}"));
                }
                if let Some(index) = selected {
                    node.i32(prop::SELECTED_INDEX, index as i32);
                }
                labelled(&mut node, &props.label);
                if props.disabled {
                    node.bool(prop::ENABLED, false);
                }
                node.option_values = values;
                node.handlers.select = props.on_input;
                node.opt_f32(prop::WIDTH, props.width);
                node.opt_f32(prop::HEIGHT, props.height);
                self.with_label(&props.label, node)
            }
            ComponentKind::DropdownOption => {
                let mut node = AndroidNode::new(kind::SPACER);
                let label = props.label.clone().into_owned();
                let value = if props.value.is_empty() {
                    label.clone()
                } else {
                    props.value.clone()
                };
                node.option = Some(OptionMarker {
                    label,
                    value,
                    selected: props.selected,
                });
                node
            }
            ComponentKind::ProgressBar => {
                let mut node = AndroidNode::new(kind::PROGRESS);
                node.f32(prop::VALUE, props.number);
                node.f32(prop::MIN, props.min);
                node.f32(prop::MAX, props.max);
                labelled(&mut node, &props.label);
                if props.disabled {
                    node.bool(prop::ENABLED, false);
                }
                node.opt_f32(prop::WIDTH, props.width);
                node.opt_f32(prop::HEIGHT, props.height);
                self.with_label(&props.label, node)
            }
            ComponentKind::LoadingSpinner => {
                let mut node = AndroidNode::new(kind::LOADING);
                labelled(&mut node, &props.label);
                if props.disabled {
                    node.bool(prop::ENABLED, false);
                }
                node
            }
            ComponentKind::TextArea => {
                let mut node = AndroidNode::new(kind::TEXT_AREA);
                node.str(prop::TEXT, props.value.clone());
                labelled(&mut node, &props.label);
                node.handlers.input = props.on_input;
                node
            }
            ComponentKind::Image => {
                let mut node = AndroidNode::new(kind::IMAGE);
                if !props.value.is_empty() {
                    node.str(prop::SRC, props.value.clone());
                }
                labelled(&mut node, &props.label);
                node
            }
            ComponentKind::Divider => AndroidNode::new(kind::DIVIDER),
            ComponentKind::Badge => {
                let mut node = AndroidNode::new(kind::BADGE);
                set_text(&mut node, &props.label);
                node
            }
            ComponentKind::Link => {
                let mut node = AndroidNode::new(kind::LINK);
                set_text(&mut node, &props.label);
                if !props.value.is_empty() {
                    node.str(prop::HREF, props.value.clone());
                }
                node.handlers.click = props.on_click;
                node
            }
            // The retained renderer has no handler for closing a dialog, so the
            // click slot of the props is the dismiss handler here.
            // An explainer dialog is a spotlight whose callout is a dialog.
            ComponentKind::Dialog if props.spotlight.is_some() => {
                self.spotlight_node(&mut props, children)
            }
            ComponentKind::Dialog => {
                let mut node = AndroidNode::new(kind::DIALOG);
                set_text(&mut node, &props.label);
                node.children = children;
                node.handlers.dismiss = props.on_click;
                node
            }
            // The title rides TEXT, the message SPOT_MESSAGE and the dismiss handler the
            // click slot, as for a Dialog. The children are the callout's content.
            ComponentKind::Spotlight => self.spotlight_node(&mut props, children),
            ComponentKind::TabBar => {
                let mut node = AndroidNode::new(kind::TAB_BAR);
                node.children = children;
                labelled(&mut node, &props.label);
                node
            }
            ComponentKind::Tab => {
                let mut node = AndroidNode::new(kind::TAB);
                set_text(&mut node, &props.label);
                node.bool(prop::SELECTED, props.selected);
                node.handlers.click = props.on_click;
                node
            }
            ComponentKind::List => {
                let mut node = AndroidNode::new(kind::COLUMN);
                node.i32(prop::ROLE, Role::List.as_u16() as i32);
                labelled(&mut node, &props.label);
                node.children = children;
                node
            }
            ComponentKind::ListItem => {
                let mut node = AndroidNode::new(kind::LIST_ITEM);
                set_text(&mut node, &props.label);
                node.bool(prop::SELECTED, props.selected);
                node.children = children;
                node.handlers.click = props.on_click;
                node
            }
            ComponentKind::Table => {
                let mut node = AndroidNode::new(kind::TABLE);
                labelled(&mut node, &props.label);
                node.children = children;
                node
            }
            ComponentKind::TableRow => {
                let mut node = AndroidNode::new(kind::TABLE_ROW);
                if !props.items.is_empty() {
                    let cells: Vec<&str> = props.items.iter().map(|c| c.as_ref()).collect();
                    node.str(prop::ITEMS, cells.join("\u{1f}"));
                }
                node.bool(prop::SELECTED, props.selected);
                labelled(&mut node, &props.label);
                node.children = children;
                node.handlers.click = props.on_click;
                node
            }
            ComponentKind::RichText => {
                let mut column = AndroidNode::new(kind::COLUMN);
                if !props.label.is_empty() {
                    let title = self.text(TextProps {
                        content: TextContent::Static(props.label.clone()),
                        size: 20.0,
                        role: Role::Heading,
                        wrap: WrapMode::NoWrap,
                        align: TextAlign::Start,
                        ellipsis: false,
                    });
                    column.children.push(title);
                }
                column.children.push(self.text(TextProps {
                    content: TextContent::Static(props.value.clone().into()),
                    size: 16.0,
                    role: Role::Label,
                    wrap: WrapMode::Word,
                    align: TextAlign::Start,
                    ellipsis: false,
                }));
                column.children.extend(children);
                column
            }
            ComponentKind::Icon => {
                let glyph = if props.detail.is_empty() {
                    Cow::Borrowed("\u{25c6}")
                } else {
                    props.detail.clone()
                };
                let mut node = self.text(TextProps {
                    content: TextContent::Static(glyph),
                    size: 20.0,
                    role: Role::Image,
                    wrap: WrapMode::NoWrap,
                    align: TextAlign::Start,
                    ellipsis: false,
                });
                labelled(&mut node, &props.label);
                node
            }
            ComponentKind::DragHandle => {
                let mut node = AndroidNode::new(kind::BUTTON);
                node.str(prop::TEXT, "\u{22ee}\u{22ee}");
                node.i32(prop::APPEARANCE, 1);
                labelled(&mut node, &props.label);
                node.handlers.click = props.on_click;
                node
            }
            // Without the SVG feature the parser and rasteriser are not linked.
            // The image becomes an empty Stack of the given size that still
            // carries the label.
            #[cfg(not(feature = "render-android-svg"))]
            ComponentKind::Svg => {
                let mut node = AndroidNode::new(kind::STACK);
                labelled(&mut node, &props.label);
                node
            }
            #[cfg(feature = "render-android-svg")]
            ComponentKind::Svg => {
                let source = props
                    .markup
                    .as_ref()
                    .map_or(props.value.as_str(), |m| m.as_str());
                let mut node = AndroidNode::new(kind::IMAGE);
                let url = self.svg.borrow_mut().data_url(
                    source,
                    props.width,
                    props.height,
                    self.viewport.density,
                );
                if let Some(url) = url {
                    node.str(prop::SRC, url);
                }
                labelled(&mut node, &props.label);
                node
            }
            ComponentKind::ThemeProvider => {
                let mut node = AndroidNode::new(match props.value.as_str() {
                    "dark" | "light" => kind::THEME_PROVIDER,
                    _ => kind::COLUMN,
                });
                node.children = children;
                match props.value.as_str() {
                    "dark" => node.stamp_theme(THEME_DARK),
                    "light" => node.stamp_theme(THEME_LIGHT),
                    _ => {}
                }
                node
            }
            _ => {
                let mut column = AndroidNode::new(kind::COLUMN);
                if !props.label.is_empty() {
                    let label = self.text(TextProps {
                        content: TextContent::Static(props.label.clone()),
                        size: 16.0,
                        role: Role::Label,
                        wrap: WrapMode::NoWrap,
                        align: TextAlign::Start,
                        ellipsis: false,
                    });
                    column.children.push(label);
                }
                column.children.extend(children);
                column
            }
        };
        if props.disabled
            && matches!(
                props.kind,
                ComponentKind::Button
                    | ComponentKind::Checkbox
                    | ComponentKind::TextInput
                    | ComponentKind::Switch
                    | ComponentKind::Radio
                    | ComponentKind::TextArea
                    | ComponentKind::Link
                    | ComponentKind::Tab
                    | ComponentKind::ListItem
                    | ComponentKind::Image
                    | ComponentKind::Divider
                    | ComponentKind::Badge
                    | ComponentKind::Dialog
                    | ComponentKind::TabBar
                    | ComponentKind::List
                    | ComponentKind::Table
                    | ComponentKind::TableRow
                    | ComponentKind::RichText
                    | ComponentKind::Icon
                    | ComponentKind::DragHandle
                    | ComponentKind::Svg
                    | ComponentKind::ThemeProvider
            )
        {
            node.bool(prop::ENABLED, false);
        }
        // Dropdown and ProgressBar set their size on the inner widget above.
        if matches!(
            props.kind,
            ComponentKind::Switch
                | ComponentKind::Radio
                | ComponentKind::LoadingSpinner
                | ComponentKind::TextArea
                | ComponentKind::Image
                | ComponentKind::Divider
                | ComponentKind::Badge
                | ComponentKind::Link
                | ComponentKind::Dialog
                | ComponentKind::TabBar
                | ComponentKind::Tab
                | ComponentKind::List
                | ComponentKind::ListItem
                | ComponentKind::Table
                | ComponentKind::TableRow
                | ComponentKind::RichText
                | ComponentKind::Icon
                | ComponentKind::DragHandle
                | ComponentKind::Svg
                | ComponentKind::ThemeProvider
        ) {
            node.opt_f32(prop::WIDTH, props.width);
            node.opt_f32(prop::HEIGHT, props.height);
        }
        node
    }
}
