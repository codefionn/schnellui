//! The retained node tree a render produces.

use std::collections::BTreeMap;

use schnellui::template::{ChangeHandler, ClickHandler, ComponentRef, InputHandler, ToggleHandler};

use super::ops::{prop, Op};

/// A property value.
#[derive(Clone, Debug)]
pub(crate) enum Value {
    Str(String),
    F32(f32),
    I32(i32),
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Str(a), Self::Str(b)) => a == b,
            (Self::F32(a), Self::F32(b)) => a.to_bits() == b.to_bits(),
            (Self::I32(a), Self::I32(b)) => a == b,
            _ => false,
        }
    }
}

impl Value {
    pub(crate) fn set_op(&self, id: u32, prop: u8) -> Op {
        match self {
            Self::Str(value) => Op::SetStr {
                id,
                prop,
                value: value.clone(),
            },
            Self::F32(value) => Op::SetF32 {
                id,
                prop,
                value: *value,
            },
            Self::I32(value) => Op::SetI32 {
                id,
                prop,
                value: *value,
            },
        }
    }
}

#[derive(Default)]
pub(crate) struct Handlers {
    pub click: Option<ClickHandler>,
    pub toggle: Option<ToggleHandler>,
    pub change: Option<ChangeHandler>,
    pub input: Option<InputHandler>,
    /// Dropdown selection. Gets the value of the chosen option.
    pub select: Option<InputHandler>,
    /// Dialog dismissal.
    pub dismiss: Option<ClickHandler>,
}

/// A `DropdownOption` component. It is no view: the Dropdown above it folds it
/// into its ITEMS, and any other parent drops it.
pub(crate) struct OptionMarker {
    pub label: String,
    pub value: String,
    pub selected: bool,
}

/// What a size query measures. The host gets it as SHOW_TARGET once ids exist.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum QueryTarget {
    Parent,
    Component(ComponentRef),
}

/// One node of the rendered tree. This is the [`AndroidTemplate`] node type.
///
/// [`AndroidTemplate`]: super::AndroidTemplate
pub struct AndroidNode {
    /// Zero until the diff assigns one. Ids are never reused within a mount.
    pub(crate) id: u32,
    pub(crate) kind: u8,
    pub(crate) key: Option<String>,
    pub(crate) props: BTreeMap<u8, Value>,
    pub(crate) children: Vec<AndroidNode>,
    pub(crate) handlers: Handlers,
    /// Set on a `DropdownOption` node.
    pub(crate) option: Option<OptionMarker>,
    /// The values of a Dropdown's options, in ITEMS order.
    pub(crate) option_values: Vec<String>,
    /// Zero for the system theme, else a CREATE_THEMED theme code.
    pub(crate) theme: u8,
    /// The reference `component_ref` attached to this node.
    pub(crate) component_ref: Option<ComponentRef>,
    /// The target of this node's size query. SHOW_TARGET itself is filled in
    /// after the diff, see `queries`.
    pub(crate) query: Option<QueryTarget>,
    /// The reference a Spotlight points at. SPOT_TARGET is filled in after the
    /// diff, see `queries`.
    pub(crate) spotlight_target: Option<ComponentRef>,
}

impl AndroidNode {
    pub(crate) fn new(kind: u8) -> Self {
        Self {
            id: 0,
            kind,
            key: None,
            props: BTreeMap::new(),
            children: Vec::new(),
            handlers: Handlers::default(),
            option: None,
            option_values: Vec::new(),
            theme: 0,
            component_ref: None,
            query: None,
            spotlight_target: None,
        }
    }

    pub(crate) fn f32(&mut self, prop: u8, value: f32) {
        self.props.insert(prop, Value::F32(value));
    }

    pub(crate) fn opt_f32(&mut self, prop: u8, value: Option<f32>) {
        if let Some(value) = value {
            self.f32(prop, value);
        }
    }

    pub(crate) fn i32(&mut self, prop: u8, value: i32) {
        self.props.insert(prop, Value::I32(value));
    }

    pub(crate) fn bool(&mut self, prop: u8, value: bool) {
        self.i32(prop, value as i32);
    }

    pub(crate) fn str(&mut self, prop: u8, value: impl Into<String>) {
        self.props.insert(prop, Value::Str(value.into()));
    }

    pub(crate) fn pad(&mut self, left: f32, top: f32, right: f32, bottom: f32) {
        self.f32(prop::PAD_LEFT, left);
        self.f32(prop::PAD_TOP, top);
        self.f32(prop::PAD_RIGHT, right);
        self.f32(prop::PAD_BOTTOM, bottom);
    }

    /// Gives this node and its descendants `theme`, down to nodes that already
    /// have one. A nested ThemeProvider stamped its own subtree before.
    pub(crate) fn stamp_theme(&mut self, theme: u8) {
        if self.theme != 0 {
            return;
        }
        self.theme = theme;
        for child in &mut self.children {
            child.stamp_theme(theme);
        }
    }

    /// Drops option markers that no Dropdown consumed.
    pub(crate) fn prune_options(&mut self) {
        self.children.retain(|c| c.option.is_none());
        for child in &mut self.children {
            child.prune_options();
        }
    }

    /// The node with this id, searching the subtree.
    pub(crate) fn find_mut(&mut self, id: u32) -> Option<&mut AndroidNode> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter_mut().find_map(|c| c.find_mut(id))
    }
}
