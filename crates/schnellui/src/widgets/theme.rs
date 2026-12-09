//! The **design system** (SOUL §8.1): every colour the widget set paints comes
//! from the runtime-selected [`Theme`] — one struct of named tokens, not scattered
//! literals — so a whole visual identity swaps in one call. Ready-made theme
//! instances live in the separate `schnellui::theme` crate.
//!
//! The theme is read at **build and dispatch time** from the app-owned
//! [`crate::widgets::Runtime`]. [`ThemeProvider`] explicitly overrides that value for one
//! subtree and remembers it for later interaction-driven repaints.
//!
//! A mounted tree is a static skeleton (SOUL §3.3), so a whole-app change must
//! reconstruct the tree. Applications using the umbrella crate can opt into
//! `App::mount_themed*`; it retains a view factory and performs that reconstruction
//! automatically for explicit, reactive, animated, and native light/dark changes.
//! A one-shot mount supplies its theme through the app [`crate::widgets::Context`]. The
//! runtime-selected theme deliberately survives [`crate::widgets::reset`], so every
//! remount of that app inherits the choice.

use std::cell::Cell;
use std::cell::RefCell;
use std::rc::Rc;

use schnellui::scene::{Color, Scene, WidgetId};
use slotmap::SecondaryMap;
use smallvec::SmallVec;

use crate::widgets::{BuildCtx, View};

/// The **physical** design tokens (SOUL §8.1): geometry is design too. A theme
/// that only recolours is a coat of paint; these four knobs reshape every
/// control — square it, pill it, thicken it, or float it on a hard shadow — so
/// a design system swap physically rebuilds the widgets, not just their fill.
/// Like the colour tokens, each names a *role* (how round, how dense, how
/// inked), never a widget.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Corner-rounding multiplier on every control's classic radius. `1.0` is
    /// the classic look, `0.0` squares everything (pill tracks, knobs and dots
    /// included), large values grow toward pills — [`Shape::radius`] clamps at
    /// half-height so nothing over-rounds.
    pub roundness: f32,
    /// Control padding/size multiplier — the density axis. `1.0` classic,
    /// `>1` chunky, `<1` compact. Applied through [`Shape::pad`] to paddings
    /// and to the toggles' intrinsic boxes.
    pub density: f32,
    /// Ink-frame width around filled controls (button, badge, checkbox, text
    /// input), painted in the [`Theme::outline`] colour. `0.0` = frameless.
    pub frame: f32,
    /// Hard block-shadow offset (down-right, painted in the [`Theme::text`]
    /// ink — the neo-brutalist float). `0.0` = flat.
    pub shadow: f32,
}

impl Shape {
    /// The classic geometry every original palette wears — multiplies out to
    /// exactly the widget constants' historical values (the covenant with old
    /// shots, SOUL §7.3).
    pub const CLASSIC: Shape = Shape {
        roundness: 1.0,
        density: 1.0,
        frame: 0.0,
        shadow: 0.0,
    };

    /// A control's corner radius: its `classic` radius scaled by roundness,
    /// clamped to the pill limit (`height / 2`) so large roundness saturates
    /// into a pill instead of inverting the corners.
    pub fn radius(&self, classic: f32, height: f32) -> f32 {
        (classic * self.roundness).min(height * 0.5)
    }

    /// An intrinsically-round part's radius (switch track/knob, radio rings,
    /// badge pill): already a pill at `1.0`, so roundness only *squares* it —
    /// values above `1.0` clamp (a pill cannot get rounder).
    pub fn pill(&self, height: f32) -> f32 {
        height * 0.5 * self.roundness.min(1.0)
    }

    /// A classic padding/size scaled by the density axis.
    pub fn pad(&self, classic: f32) -> f32 {
        classic * self.density
    }

    /// Linearly interpolates physical design tokens. This is used by a themed
    /// [`schnellui::App`](https://docs.rs/schnellui) while rebuilding transition
    /// frames; geometry and colour therefore arrive at the same intermediate
    /// design instead of controls snapping at the end of a palette fade.
    pub fn lerp(self, other: Shape, amount: f32) -> Shape {
        let t = amount.clamp(0.0, 1.0);
        let f = |a: f32, b: f32| a + (b - a) * t;
        Shape {
            roundness: f(self.roundness, other.roundness),
            density: f(self.density, other.density),
            frame: f(self.frame, other.frame),
            shadow: f(self.shadow, other.shadow),
        }
    }
}

/// Optional visual channels applied for one interaction state.
///
/// Keeping the channels independent lets a theme use a quiet border-only hover,
/// invert only a label, replace only the surface, or coordinate all three. Raw
/// content surfaces such as terminals and document editors deliberately opt out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InteractionStyle {
    pub background: Option<Color>,
    pub foreground: Option<Color>,
    pub border: Option<Color>,
}

impl InteractionStyle {
    pub const NONE: Self = Self {
        background: None,
        foreground: None,
        border: None,
    };

    pub const fn background(color: Color) -> Self {
        Self {
            background: Some(color),
            ..Self::NONE
        }
    }

    pub const fn foreground(color: Color) -> Self {
        Self {
            foreground: Some(color),
            ..Self::NONE
        }
    }

    pub const fn border(color: Color) -> Self {
        Self {
            border: Some(color),
            ..Self::NONE
        }
    }

    pub const fn all(background: Color, foreground: Color, border: Color) -> Self {
        Self {
            background: Some(background),
            foreground: Some(foreground),
            border: Some(border),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InteractionStates {
    pub hover: InteractionStyle,
    pub focus: InteractionStyle,
    pub active: InteractionStyle,
}

impl InteractionStates {
    pub const NONE: Self = Self {
        hover: InteractionStyle::NONE,
        focus: InteractionStyle::NONE,
        active: InteractionStyle::NONE,
    };
}

/// Coarse component families that can receive theme-level interaction overrides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionComponent {
    Button,
    /// A button with the solid accent fill. A wash that suits an outlined or bare button
    /// barely shows on the fill, so a theme may style it apart. Without
    /// `ComponentInteractions::filled_button` it takes the states of `Button`.
    FilledButton,
    Navigation,
    Toggle,
    Editable,
    RawSurface,
}

/// Optional component-specific interaction states. `None` inherits the theme's
/// global states; raw surfaces and editables retain safe state-specific defaults
/// unless explicitly overridden.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ComponentInteractions {
    pub button: Option<InteractionStates>,
    /// States of a solid, accent-filled button. `None` takes `button`.
    pub filled_button: Option<InteractionStates>,
    pub navigation: Option<InteractionStates>,
    pub toggle: Option<InteractionStates>,
    pub editable: Option<InteractionStates>,
    pub raw_surface: Option<InteractionStates>,
}

impl ComponentInteractions {
    pub const NONE: Self = Self {
        button: None,
        filled_button: None,
        navigation: None,
        toggle: None,
        editable: None,
        raw_surface: None,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionState {
    Hover,
    Focus,
    Active,
}

/// The look of spotlights (on-screen highlights that point at one element) and
/// of explainer dialogs. Every token is optional: `None` derives it from the
/// theme's colours and shape, so a theme that never sets one keeps the classic
/// look (a dim in the text ink, an accent ring, a popup-like callout).
///
/// A `Spotlight` or an explainer `Dialog` can override single tokens for one
/// instance; those win over the theme's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpotlightStyle {
    /// The dim over everything but the hole. Derived: the text colour at
    /// about 60% opacity, or black at the same strength when the text is
    /// lighter than the page (a dark theme).
    pub scrim: Option<Color>,
    /// The ring around the hole. Derived: the accent.
    pub ring: Option<Color>,
    /// Stroke width of the ring. Derived: 2.
    pub ring_width: Option<f32>,
    /// How far the hole reaches past the target's box. Derived: 6.
    pub hole_padding: Option<f32>,
    /// Corner radius of the hole and ring. Derived: the control radius of
    /// [`Shape`] plus half the padding.
    pub hole_radius: Option<f32>,
    /// The callout's fill. Derived: [`Theme::surface`].
    pub callout_surface: Option<Color>,
    /// The callout's text. Derived: [`Theme::text`].
    pub callout_text: Option<Color>,
    /// The callout's border, and the arrow's. Derived: [`Theme::outline`].
    pub callout_border: Option<Color>,
    /// Whether the callout floats on a shadow. Derived: yes.
    pub callout_shadow: Option<bool>,
    /// The callout's corner radius. Derived: the popup radius of [`Shape`].
    pub callout_radius: Option<f32>,
    /// Padding inside the callout. Derived: 14.
    pub callout_padding: Option<f32>,
    /// How far the arrow's tip sticks out of the callout. Derived: 7.
    pub arrow_size: Option<f32>,
    /// Space between the hole and a callout without an arrow. Derived: 8.
    pub gap: Option<f32>,
}

impl SpotlightStyle {
    /// Every token derived from the theme.
    pub const AUTO: SpotlightStyle = SpotlightStyle {
        scrim: None,
        ring: None,
        ring_width: None,
        hole_padding: None,
        hole_radius: None,
        callout_surface: None,
        callout_text: None,
        callout_border: None,
        callout_shadow: None,
        callout_radius: None,
        callout_padding: None,
        arrow_size: None,
        gap: None,
    };

    /// `self` with every token it leaves open taken from `base`.
    pub fn over(self, base: SpotlightStyle) -> SpotlightStyle {
        SpotlightStyle {
            scrim: self.scrim.or(base.scrim),
            ring: self.ring.or(base.ring),
            ring_width: self.ring_width.or(base.ring_width),
            hole_padding: self.hole_padding.or(base.hole_padding),
            hole_radius: self.hole_radius.or(base.hole_radius),
            callout_surface: self.callout_surface.or(base.callout_surface),
            callout_text: self.callout_text.or(base.callout_text),
            callout_border: self.callout_border.or(base.callout_border),
            callout_shadow: self.callout_shadow.or(base.callout_shadow),
            callout_radius: self.callout_radius.or(base.callout_radius),
            callout_padding: self.callout_padding.or(base.callout_padding),
            arrow_size: self.arrow_size.or(base.arrow_size),
            gap: self.gap.or(base.gap),
        }
    }

    /// Every token as a concrete value under `theme`, with `self` taking
    /// precedence over `theme.spotlight`.
    pub fn resolve(self, theme: Theme) -> ResolvedSpotlightStyle {
        let s = self.over(theme.spotlight);
        ResolvedSpotlightStyle {
            scrim: s.scrim.unwrap_or_else(|| derived_scrim(theme)),
            ring: s.ring.unwrap_or(theme.accent),
            ring_width: s.ring_width.unwrap_or(2.0).max(0.0),
            hole_padding: s.hole_padding.unwrap_or(6.0).max(0.0),
            hole_radius: s.hole_radius.map(|r| r.max(0.0)),
            callout_surface: s.callout_surface.unwrap_or(theme.surface),
            callout_text: s.callout_text.unwrap_or(theme.text),
            callout_border: s.callout_border.unwrap_or(theme.outline),
            callout_shadow: s.callout_shadow.unwrap_or(true),
            callout_radius: s
                .callout_radius
                .unwrap_or_else(|| theme.shape.radius(6.0, 24.0).min(10.0))
                .max(0.0),
            callout_padding: s.callout_padding.unwrap_or(14.0).max(0.0),
            arrow_size: s.arrow_size.unwrap_or(7.0).max(0.0),
            gap: s.gap.unwrap_or(8.0).max(0.0),
            frame: theme.shape.frame.max(1.0),
        }
    }
}

/// Whether `theme` has light text on a darker page. A spotlight dims such a
/// theme with black: the text colour would veil the page in grey.
pub(crate) fn dims_with_black(theme: &Theme) -> bool {
    luminance(theme.text) > luminance(theme.page)
}

/// The scrim a spotlight uses when neither the theme nor the instance sets one.
pub(crate) fn derived_scrim(theme: Theme) -> Color {
    if dims_with_black(&theme) {
        Color::rgba(0, 0, 0, 150)
    } else {
        Color::rgba(theme.text.r, theme.text.g, theme.text.b, 150)
    }
}

/// A [`SpotlightStyle`] with every token settled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedSpotlightStyle {
    pub scrim: Color,
    pub ring: Color,
    pub ring_width: f32,
    pub hole_padding: f32,
    /// `None` follows the theme's control radius at the hole's height.
    pub hole_radius: Option<f32>,
    pub callout_surface: Color,
    pub callout_text: Color,
    pub callout_border: Color,
    pub callout_shadow: bool,
    pub callout_radius: f32,
    pub callout_padding: f32,
    pub arrow_size: f32,
    pub gap: f32,
    /// Stroke of the callout's border and of the arrow's outline: the theme's
    /// frame, at least a hairline.
    pub frame: f32,
}

/// The design-system tokens (SOUL §8.1). Each token names a *role* in the UI,
/// not a widget: the accent is one colour whether it fills a button, underlines
/// a tab, or tints a focused input's border — that sameness is what makes a
/// palette read as one design.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    /// primary content text.
    pub text: Color,
    /// secondary text: placeholders, captions.
    pub text_muted: Color,
    /// widget surfaces at rest (inputs, unselected tabs/items/cells, checkbox box).
    pub surface: Color,
    /// the alternate/raised surface (the table header row).
    pub surface_muted: Color,
    /// hairline separators (divider, table grid lines).
    pub separator: Color,
    /// control outlines at rest (the text input border).
    pub outline: Color,
    /// the brand accent: button fill, link text, tab indicator, slider/progress
    /// fill, switch-on track, radio dot, focused input border.
    pub accent: Color,
    /// text/glyphs sitting on an accent surface (the button label).
    pub on_accent: Color,
    /// the light accent wash behind anything selected (tab, list item, table
    /// row, dropdown option) and an open dropdown's trigger.
    pub selection: Color,
    /// global hover, keyboard-focus, and active/pressed visual channels.
    pub interactions: InteractionStates,
    /// optional interaction-state overrides for selected component families.
    pub component_interactions: ComponentInteractions,
    /// the text-selection highlight inside editable text.
    pub text_selection: Color,
    /// a disabled control's surface.
    pub disabled: Color,
    /// the affirmative mark (the checkbox check).
    pub positive: Color,
    /// the attention surface (the badge pill).
    pub attention: Color,
    /// the media placeholder fill (an image/icon with no pixels yet).
    pub media: Color,
    /// the page background behind the widget tree — hosts pass it to their
    /// clear color so the window matches the design.
    pub page: Color,
    /// the physical geometry tokens — roundness, density, frame, shadow
    /// (SOUL §8.1): a design system reshapes controls, not just recolours them.
    pub shape: Shape,
    /// how spotlights and explainer dialogs look (see [`SpotlightStyle`]).
    /// [`SpotlightStyle::AUTO`] derives all of it from the colours above.
    pub spotlight: SpotlightStyle,
}

impl Theme {
    pub fn interaction_style(
        self,
        component: InteractionComponent,
        state: InteractionState,
    ) -> InteractionStyle {
        let override_states = match component {
            InteractionComponent::Button => self.component_interactions.button,
            InteractionComponent::FilledButton => match self.component_interactions.filled_button {
                Some(states) => Some(states),
                None => self.component_interactions.button,
            },
            InteractionComponent::Navigation => self.component_interactions.navigation,
            InteractionComponent::Toggle => self.component_interactions.toggle,
            InteractionComponent::Editable => self.component_interactions.editable,
            InteractionComponent::RawSurface => self.component_interactions.raw_surface,
        };
        let states = override_states.unwrap_or(match component {
            InteractionComponent::Editable => InteractionStates {
                hover: InteractionStyle {
                    border: self.interactions.hover.border,
                    ..InteractionStyle::NONE
                },
                focus: self.interactions.focus,
                active: InteractionStyle::NONE,
            },
            InteractionComponent::RawSurface => InteractionStates {
                hover: InteractionStyle::NONE,
                focus: self.interactions.focus,
                active: InteractionStyle::NONE,
            },
            _ => self.interactions,
        });
        let mut style = match state {
            InteractionState::Hover => states.hover,
            InteractionState::Focus => states.focus,
            InteractionState::Active => states.active,
        };
        if state == InteractionState::Focus && style.border == Some(self.accent) {
            style.border = Some(self.focus_color());
        }
        style
    }

    /// The unfilled part of a slider or progress bar, and the edge of an
    /// empty image well: the media grey, darkened toward the outline until it
    /// reads at 3:1 against the page (WCAG 1.4.11).
    pub fn track_color(self) -> Color {
        for step in 0..=10 {
            let candidate = mix_color(self.media, self.outline, step as f32 / 10.0);
            if contrast_ratio(candidate, self.page) >= 3.0 {
                return candidate;
            }
        }
        self.outline
    }

    /// The colour of small state marks drawn on the page or on a selection
    /// fill: tab underlines, selection rails, progress and slider fills, the
    /// spinner. The accent when it reads against the page and the selection
    /// fill, else the text colour (a yellow accent on a cream page).
    pub fn indicator_color(self) -> Color {
        if contrast_ratio(self.accent, self.page) >= 3.0
            && contrast_ratio(self.accent, self.selection) >= 2.0
        {
            self.accent
        } else {
            self.text
        }
    }

    /// Focus-indicator color shared by the native HTML and wgpu renderers.
    ///
    /// The brand accent is preserved when it already has at least 3:1 contrast
    /// against every common adjacent surface. Otherwise it is moved toward the
    /// black/white pole with the best worst-case contrast until it reaches that
    /// WCAG non-text contrast threshold. This keeps focus recognizable as an
    /// accent while preventing low-contrast palettes (notably yellow or pastel
    /// accents on light surfaces) from making keyboard focus disappear.
    pub fn focus_color(self) -> Color {
        const MIN_CONTRAST: f32 = 3.0;
        // The ring sits beside a control (outside it, past a gap) or inside a
        // row, tab or field, so it meets these backgrounds, never an accent
        // fill.
        let backgrounds = [self.page, self.surface, self.surface_muted, self.selection];
        let minimum_contrast = |candidate| {
            backgrounds
                .iter()
                .map(|background| contrast_ratio(candidate, *background))
                .fold(f32::INFINITY, f32::min)
        };
        if minimum_contrast(self.accent) >= MIN_CONTRAST {
            return self.accent;
        }

        let black_score = minimum_contrast(Color::BLACK);
        let white_score = minimum_contrast(Color::WHITE);
        let pole = if black_score >= white_score {
            Color::BLACK
        } else {
            Color::WHITE
        };
        for step in 1..=20 {
            let amount = step as f32 / 20.0;
            let candidate = mix_color(self.accent, pole, amount);
            if minimum_contrast(candidate) >= MIN_CONTRAST {
                return candidate;
            }
        }
        pole
    }

    /// The outline of a field that failed validation, such as a required field
    /// a submit found empty.
    ///
    /// Themes carry no dedicated error token (adding one would break every
    /// theme literal outside this crate), so this is the `attention` color,
    /// moved toward the text color until it reaches 3:1 against the page and
    /// the field surface, the WCAG non-text contrast an outline needs. The
    /// built-in themes already use a red attention color that passes as is.
    pub fn invalid_color(self) -> Color {
        const MIN_CONTRAST: f32 = 3.0;
        let worst = |candidate| {
            contrast_ratio(candidate, self.page).min(contrast_ratio(candidate, self.surface))
        };
        if worst(self.attention) >= MIN_CONTRAST {
            return self.attention;
        }
        for step in 1..=20 {
            let candidate = mix_color(self.attention, self.text, step as f32 / 20.0);
            if worst(candidate) >= MIN_CONTRAST {
                return candidate;
            }
        }
        self.text
    }

    /// Text color for links and other accent-colored text.
    ///
    /// The accent is kept when it reads as text (4.5:1) on both the page and
    /// the surface. A pale or bright accent (a yellow or pastel brand) is moved
    /// toward the theme's text color until it does, so links stay legible
    /// without a palette having to carry a second accent.
    pub fn link_color(self) -> Color {
        const MIN_CONTRAST: f32 = 4.5;
        let worst = |candidate| {
            contrast_ratio(candidate, self.page).min(contrast_ratio(candidate, self.surface))
        };
        if worst(self.accent) >= MIN_CONTRAST {
            return self.accent;
        }
        for step in 1..=20 {
            let candidate = mix_color(self.accent, self.text, step as f32 / 20.0);
            if worst(candidate) >= MIN_CONTRAST {
                return candidate;
            }
        }
        self.text
    }

    /// White or near-black, whichever reads better on `fill`: the label color
    /// for badges and other text painted on a status color.
    pub fn ink_on(self, fill: Color) -> Color {
        let dark = Color::rgb(0x14, 0x12, 0x0e);
        if contrast_ratio(Color::WHITE, fill) >= contrast_ratio(dark, fill).min(4.5) {
            Color::WHITE
        } else {
            dark
        }
    }

    /// Linearly interpolates all colour and physical tokens.
    ///
    /// Components are interpolated in straight sRGB byte space. The method is
    /// deterministic and clamps `amount` to `0..=1`.
    pub fn lerp(self, other: Theme, amount: f32) -> Theme {
        fn channel(a: u8, b: u8, t: f32) -> u8 {
            (a as f32 + (b as f32 - a as f32) * t).round() as u8
        }
        fn color(a: Color, b: Color, t: f32) -> Color {
            Color::rgba(
                channel(a.r, b.r, t),
                channel(a.g, b.g, t),
                channel(a.b, b.b, t),
                channel(a.a, b.a, t),
            )
        }
        fn optional_color(a: Option<Color>, b: Option<Color>, t: f32) -> Option<Color> {
            if t <= 0.0 {
                return a;
            }
            if t >= 1.0 {
                return b;
            }
            match (a, b) {
                (Some(a), Some(b)) => Some(color(a, b, t)),
                (Some(a), None) => Some(color(a, Color::rgba(a.r, a.g, a.b, 0), t)),
                (None, Some(b)) => Some(color(Color::rgba(b.r, b.g, b.b, 0), b, t)),
                (None, None) => None,
            }
        }
        fn style(a: InteractionStyle, b: InteractionStyle, t: f32) -> InteractionStyle {
            InteractionStyle {
                background: optional_color(a.background, b.background, t),
                foreground: optional_color(a.foreground, b.foreground, t),
                border: optional_color(a.border, b.border, t),
            }
        }
        fn states(a: InteractionStates, b: InteractionStates, t: f32) -> InteractionStates {
            InteractionStates {
                hover: style(a.hover, b.hover, t),
                focus: style(a.focus, b.focus, t),
                active: style(a.active, b.active, t),
            }
        }
        fn optional_states(
            a: Option<InteractionStates>,
            b: Option<InteractionStates>,
            t: f32,
        ) -> Option<InteractionStates> {
            match (a, b) {
                (Some(a), Some(b)) => Some(states(a, b, t)),
                (Some(a), None) if t < 1.0 => Some(a),
                (None, Some(b)) if t > 0.0 => Some(b),
                _ if t <= 0.0 => a,
                _ => b,
            }
        }

        let t = amount.clamp(0.0, 1.0);
        Theme {
            text: color(self.text, other.text, t),
            text_muted: color(self.text_muted, other.text_muted, t),
            surface: color(self.surface, other.surface, t),
            surface_muted: color(self.surface_muted, other.surface_muted, t),
            separator: color(self.separator, other.separator, t),
            outline: color(self.outline, other.outline, t),
            accent: color(self.accent, other.accent, t),
            on_accent: color(self.on_accent, other.on_accent, t),
            selection: color(self.selection, other.selection, t),
            interactions: states(self.interactions, other.interactions, t),
            component_interactions: ComponentInteractions {
                button: optional_states(
                    self.component_interactions.button,
                    other.component_interactions.button,
                    t,
                ),
                filled_button: optional_states(
                    self.component_interactions.filled_button,
                    other.component_interactions.filled_button,
                    t,
                ),
                navigation: optional_states(
                    self.component_interactions.navigation,
                    other.component_interactions.navigation,
                    t,
                ),
                toggle: optional_states(
                    self.component_interactions.toggle,
                    other.component_interactions.toggle,
                    t,
                ),
                editable: optional_states(
                    self.component_interactions.editable,
                    other.component_interactions.editable,
                    t,
                ),
                raw_surface: optional_states(
                    self.component_interactions.raw_surface,
                    other.component_interactions.raw_surface,
                    t,
                ),
            },
            text_selection: color(self.text_selection, other.text_selection, t),
            disabled: color(self.disabled, other.disabled, t),
            positive: color(self.positive, other.positive, t),
            attention: color(self.attention, other.attention, t),
            media: color(self.media, other.media, t),
            page: color(self.page, other.page, t),
            shape: self.shape.lerp(other.shape, t),
            // Overrides do not blend: the nearer end's wins.
            spotlight: if t < 0.5 {
                self.spotlight
            } else {
                other.spotlight
            },
        }
    }
}

pub(crate) fn mix_color(a: Color, b: Color, amount: f32) -> Color {
    let t = amount.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color::rgba(
        channel(a.r, b.r),
        channel(a.g, b.g),
        channel(a.b, b.b),
        channel(a.a, b.a),
    )
}

#[inline]
fn linear_channel(channel: u8) -> f32 {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let lut = LUT.get_or_init(|| {
        let mut table = [0.0f32; 256];
        let mut i = 0usize;
        while i < 256 {
            let value = i as f32 / 255.0;
            table[i] = if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            };
            i += 1;
        }
        table
    });
    lut[channel as usize]
}

/// Relative luminance in linear-light sRGB.
pub(crate) fn luminance(color: Color) -> f32 {
    0.2126 * linear_channel(color.r)
        + 0.7152 * linear_channel(color.g)
        + 0.0722 * linear_channel(color.b)
}

/// A translucent `wash` re-weighted for a renderer that blends in linear
/// light (the wgpu sRGB target). Theme alphas are authored like CSS, which
/// blends in sRGB: there a 12% ink wash over white darkens it visibly, while
/// in linear light it barely moves and a 12% white wash over a dark surface
/// glares. The returned alpha gives the luminance the sRGB blend would give
/// over `backdrop`.
#[must_use]
pub fn wash_over(wash: Color, backdrop: Color) -> Color {
    if wash.a == 0 || wash.a == 255 {
        return wash;
    }
    let target = mix_color(backdrop, Color { a: 255, ..wash }, wash.a as f32 / 255.0);
    let (b, w, t) = (luminance(backdrop), luminance(wash), luminance(target));
    if (b - w).abs() < 1e-4 {
        return wash;
    }
    let alpha = ((b - t) / (b - w)).clamp(0.0, 1.0);
    Color {
        a: ((alpha * 255.0).round() as u8).max(1),
        ..wash
    }
}

/// WCAG contrast ratio using relative luminance in linear-light sRGB.
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let a = luminance(a);
    let b = luminance(b);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

// The widget crate owns a deterministic fallback because runtime theme selection
// must work without depending on a concrete-theme crate. `schnellui::theme::LIGHT`
// is tested against this value so the separately packaged default stays aligned.
pub const DEFAULT_THEME: Theme = Theme {
    text: Color::rgb(0x1d, 0x24, 0x2e),
    text_muted: Color::rgb(0x55, 0x61, 0x70),
    surface: Color::WHITE,
    surface_muted: Color::rgb(0xf1, 0xf3, 0xf7),
    separator: Color::rgb(0xcd, 0xd4, 0xde),
    outline: Color::rgb(0x7a, 0x86, 0x99),
    accent: Color::rgb(0x2e, 0x63, 0xd4),
    on_accent: Color::WHITE,
    selection: Color::rgb(0xb5, 0xc9, 0xf3),
    interactions: InteractionStates {
        // Hover lays a faint neutral ink wash over a row, well below the
        // accent selection fill; press a stronger one. Neither borrows the
        // focus ring's outline.
        hover: InteractionStyle::background(Color::rgba(0x1d, 0x24, 0x2e, 0x26)),
        focus: InteractionStyle::border(Color::rgb(0x2e, 0x63, 0xd4)),
        active: InteractionStyle::background(Color::rgba(0x1d, 0x24, 0x2e, 0x38)),
    },
    component_interactions: ComponentInteractions {
        // A filled button needs a stronger wash than a row before the change
        // of its colour reads.
        button: Some(InteractionStates {
            hover: InteractionStyle::background(Color::rgba(0x1d, 0x24, 0x2e, 0x40)),
            focus: InteractionStyle::border(Color::rgb(0x2e, 0x63, 0xd4)),
            active: InteractionStyle::background(Color::rgba(0x1d, 0x24, 0x2e, 0x60)),
        }),
        editable: Some(InteractionStates {
            hover: InteractionStyle::border(Color::rgb(0x4c, 0x55, 0x64)),
            focus: InteractionStyle::border(Color::rgb(0x2e, 0x63, 0xd4)),
            active: InteractionStyle::NONE,
        }),
        ..ComponentInteractions::NONE
    },
    text_selection: Color::rgb(0xcb, 0xdd, 0xfa),
    disabled: Color::rgb(0xdd, 0xe2, 0xea),
    positive: Color::rgb(0x17, 0x87, 0x45),
    attention: Color::rgb(0xc4, 0x37, 0x37),
    media: Color::rgb(0xa9, 0xb2, 0xbf),
    page: Color::rgb(0xe9, 0xec, 0xf1),
    shape: Shape::CLASSIC,
    spotlight: SpotlightStyle::AUTO,
};

impl Default for Theme {
    fn default() -> Self {
        DEFAULT_THEME
    }
}

#[derive(Clone)]
pub(crate) struct Runtime {
    selected: Rc<Cell<Theme>>,
    scoped: Rc<RefCell<ScopedThemes>>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            selected: Rc::new(Cell::new(DEFAULT_THEME)),
            scoped: Rc::new(RefCell::new(ScopedThemes::default())),
        }
    }
}

impl Runtime {
    fn with_scoped<R>(&self, access: impl FnOnce(&RefCell<ScopedThemes>) -> R) -> R {
        access(&self.scoped)
    }
}

/// The themes selected by [`ThemeProvider`]s (and by context menus for their
/// own nodes). Each distinct selection is stored once in `themes`; a node holds
/// only the small index of the entry it resolves to, so a provider over a large
/// subtree costs four bytes a node instead of a full [`Theme`] copy.
#[derive(Default)]
struct ScopedThemes {
    /// Interned entries with the number of nodes referring to each. A slot with
    /// no references is recycled through `free`.
    themes: Vec<(Theme, u32)>,
    free: Vec<u32>,
    nodes: SecondaryMap<WidgetId, u32>,
}

impl ScopedThemes {
    fn intern(&mut self, selected: Theme) -> u32 {
        if let Some(index) = self
            .themes
            .iter()
            .position(|(theme, refs)| *refs > 0 && *theme == selected)
        {
            return index as u32;
        }
        match self.free.pop() {
            Some(index) => {
                self.themes[index as usize] = (selected, 0);
                index
            }
            None => {
                self.themes.push((selected, 0));
                (self.themes.len() - 1) as u32
            }
        }
    }

    fn release(&mut self, index: u32) {
        let entry = &mut self.themes[index as usize];
        entry.1 -= 1;
        if entry.1 == 0 {
            self.free.push(index);
        }
    }

    fn set(&mut self, id: WidgetId, selected: Theme) {
        let index = self.intern(selected);
        self.themes[index as usize].1 += 1;
        if let Some(previous) = self.nodes.insert(id, index) {
            self.release(previous);
        }
    }

    fn forget(&mut self, id: WidgetId) {
        if let Some(previous) = self.nodes.remove(id) {
            self.release(previous);
        }
    }

    fn get(&self, id: WidgetId) -> Option<&Theme> {
        let index = *self.nodes.get(id)?;
        Some(&self.themes[index as usize].0)
    }

    fn clear(&mut self) {
        self.themes.clear();
        self.free.clear();
        self.nodes.clear();
    }
}

/// Sets one app runtime's design system for subsequent build and dispatch.
/// Deliberately survives [`crate::widgets::reset`] so remounts of that runtime inherit
/// the choice.
pub fn set_theme(runtime: &crate::widgets::Runtime, theme: Theme) {
    runtime.themes.selected.set(theme);
}

/// One app runtime's selected design system (SOUL §8.1). Widgets read their
/// colours here at build/dispatch time instead of from hardcoded constants.
pub fn theme(runtime: &crate::widgets::Runtime) -> Theme {
    runtime.themes.selected.get()
}

/// Runs `f` with `theme` selected in `runtime` and restores the previous value
/// afterwards, including when `f` unwinds.
pub fn with_theme<R>(
    runtime: &crate::widgets::Runtime,
    selected: Theme,
    f: impl FnOnce() -> R,
) -> R {
    struct Restore<'a>(&'a Cell<Theme>, Theme);
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }

    let cell = &runtime.themes.selected;
    let restore = Restore(cell, cell.replace(selected));
    let value = f();
    drop(restore);
    value
}

/// Returns the theme associated with a retained node.
///
/// Nodes outside a [`ThemeProvider`] use their runtime's selected theme. Scoped nodes keep
/// their provider's theme for later input-driven and dynamic repaints.
pub(crate) fn theme_for(runtime: &crate::widgets::Runtime, id: WidgetId) -> Theme {
    runtime
        .themes
        .with_scoped(|themes| themes.borrow().get(id).copied())
        .unwrap_or_else(|| theme(runtime))
}

/// [`Theme::interaction_style`] for the theme of `id`, resolved in place. Hover
/// paths ask this for every ancestor of the pointer target, so it returns the
/// small style instead of copying the whole theme out of the registry.
pub(crate) fn interaction_style_for(
    runtime: &crate::widgets::Runtime,
    id: WidgetId,
    component: InteractionComponent,
    state: InteractionState,
) -> InteractionStyle {
    runtime
        .themes
        .with_scoped(|themes| {
            themes
                .borrow()
                .get(id)
                .map(|theme| theme.interaction_style(component, state))
        })
        .unwrap_or_else(|| theme(runtime).interaction_style(component, state))
}

pub(crate) fn clear_scoped_themes(runtime: &crate::widgets::Runtime) {
    runtime
        .themes
        .with_scoped(|themes| themes.borrow_mut().clear());
}

pub(crate) fn remember_node_theme(
    runtime: &crate::widgets::Runtime,
    id: WidgetId,
    selected: Theme,
) {
    runtime
        .themes
        .with_scoped(|themes| themes.borrow_mut().set(id, selected));
}

pub(crate) fn forget_node_theme(runtime: &crate::widgets::Runtime, id: WidgetId) {
    runtime
        .themes
        .with_scoped(|themes| themes.borrow_mut().forget(id));
}

pub(crate) fn forget_node_themes(runtime: &crate::widgets::Runtime, nodes: &[WidgetId]) {
    runtime.themes.with_scoped(|themes| {
        let mut themes = themes.borrow_mut();
        if themes.nodes.is_empty() {
            return;
        }
        for &id in nodes {
            themes.forget(id);
        }
    });
}

/// Gives every node of the subtree under `id` the provider's theme, except nodes
/// an inner provider already claimed.
pub(crate) fn remember_subtree_theme(
    runtime: &crate::widgets::Runtime,
    scene: &Scene,
    id: WidgetId,
    selected: Theme,
) {
    runtime.themes.with_scoped(|themes| {
        let mut themes = themes.borrow_mut();
        // A directly nested provider returns the same root its inner provider
        // already claimed; interning first would strand a slot with no
        // references that neither reuse nor `free` ever reclaims.
        if themes.nodes.contains_key(id) {
            return;
        }
        let index = themes.intern(selected);
        let mut stack = SmallVec::<[WidgetId; 32]>::new();
        stack.push(id);
        while let Some(id) = stack.pop() {
            // Inner providers finish first and claim their whole subtree, so a
            // claimed node ends the walk below it: nesting costs one visit per
            // node instead of one per enclosing provider.
            if themes.nodes.contains_key(id) {
                continue;
            }
            themes.themes[index as usize].1 += 1;
            themes.nodes.insert(id, index);
            if let Some(node) = scene.node(id) {
                stack.extend(node.children.iter().copied());
            }
        }
    });
}

/// Allocated theme slots, live plus free (tests).
#[cfg(test)]
pub(crate) fn scoped_theme_slots(runtime: &crate::widgets::Runtime) -> usize {
    runtime
        .themes
        .with_scoped(|themes| themes.borrow().themes.len())
}

/// Number of distinct stored themes and of nodes resolving to one (tests).
#[cfg(test)]
pub(crate) fn scoped_theme_counts(runtime: &crate::widgets::Runtime) -> (usize, usize) {
    runtime.themes.with_scoped(|themes| {
        let themes = themes.borrow();
        (
            themes.themes.iter().filter(|(_, refs)| *refs > 0).count(),
            themes.nodes.len(),
        )
    })
}

/// Applies a theme to one view subtree.
///
/// The provider is structural only: it does not add a scene/layout node. Nested
/// providers work as expected, and the runtime theme is restored after the child
/// finishes building.
pub struct ThemeProvider {
    selected: Theme,
    child: Box<dyn View>,
}

impl ThemeProvider {
    pub fn new(selected: Theme, child: impl View) -> ThemeProvider {
        ThemeProvider {
            selected,
            child: Box::new(child),
        }
    }
}

impl View for ThemeProvider {
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let ThemeProvider { selected, child } = *self;
        let runtime = ctx.runtime.clone();
        let id = with_theme(&runtime, selected, || child.build(ctx, parent));
        remember_subtree_theme(&runtime, ctx.scene, id, selected);
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambient_theme_defaults_and_swaps() {
        let runtime_handle = crate::widgets::Runtime::new();
        #[allow(unused_variables)]
        let runtime = &runtime_handle;
        let default = Theme::default();
        let alternate = Theme {
            accent: Color::BLACK,
            ..default
        };
        assert_eq!(theme(runtime,), default);
        set_theme(runtime, alternate);
        assert_eq!(theme(runtime,), alternate);
        assert_eq!(theme(runtime,).accent, Color::BLACK);
        set_theme(runtime, default);
    }

    /// A widget built under a swapped theme paints that theme's tokens — the
    /// whole design system changes at the next mount (SOUL §3.3 remount rule).
    #[test]
    fn widgets_build_with_the_ambient_theme() {
        let runtime_handle = crate::widgets::Runtime::new();
        #[allow(unused_variables)]
        let runtime = &runtime_handle;
        use crate::widgets::View;
        use schnellui::scene::{Primitive, Scene, WidgetKind};

        let build_button_bg = || {
            crate::widgets::reset(runtime);
            let mut scene = Scene::new();
            let mut layout = schnellui::layout::LayoutEngine::new();
            let mut text = schnellui::text::TextShaper::new();
            let mut atlas = schnellui::text::GlyphAtlas::new(256, 256);
            let id = {
                let mut ctx = crate::widgets::BuildCtx {
                    context: crate::widgets::Context::new(),
                    runtime: runtime.clone(),
                    scene: &mut scene,
                    layout: &mut layout,
                    text: &mut text,
                    atlas: &mut atlas,
                    scale: 1.0,
                };
                Box::new(crate::widgets::Button::new("ok")).build(&mut ctx, None)
            };
            assert_eq!(scene.node(id).unwrap().kind, WidgetKind::Button);
            match scene.paint(id).unwrap().primitives[0] {
                Primitive::SolidRect { color, .. } => color,
                ref p => panic!("expected the button surface, got {p:?}"),
            }
        };
        let default = Theme::default();
        assert_eq!(build_button_bg(), default.accent);
        let alternate = Theme {
            accent: Color::BLACK,
            ..default
        };
        set_theme(runtime, alternate);
        assert_eq!(build_button_bg(), Color::BLACK);
        set_theme(runtime, default);
    }

    /// The classic shape multiplies out to the identity — the geometry covenant
    /// with old shots (SOUL §7.3).
    #[test]
    fn shape_tokens_scale_and_clamp() {
        let runtime_handle = crate::widgets::Runtime::new();
        #[allow(unused_variables)]
        let runtime = &runtime_handle;
        let classic = Shape::CLASSIC;
        assert_eq!(classic.radius(4.0, 24.0), 4.0);
        assert_eq!(classic.pill(20.0), 10.0);
        assert_eq!(classic.pad(8.0), 8.0);
        assert_eq!(Theme::default().shape, Shape::CLASSIC);

        let square = Shape {
            roundness: 0.0,
            density: 1.6,
            frame: 2.0,
            shadow: 4.0,
        };
        assert_eq!(square.radius(4.0, 24.0), 0.0);
        assert_eq!(square.pill(20.0), 0.0);
        assert!(square.pad(8.0) > 8.0);

        let round = Shape {
            roundness: 6.0,
            ..Shape::CLASSIC
        };
        assert_eq!(round.radius(4.0, 24.0), 12.0);
        assert_eq!(round.pill(20.0), 10.0);
    }

    #[test]
    fn interpolation_covers_color_and_shape_tokens() {
        let runtime_handle = crate::widgets::Runtime::new();
        #[allow(unused_variables)]
        let runtime = &runtime_handle;
        let from = Theme::default();
        let to = Theme {
            accent: Color::BLACK,
            shape: Shape {
                roundness: 0.0,
                density: 2.0,
                frame: 4.0,
                shadow: 6.0,
            },
            ..from
        };
        assert_eq!(from.lerp(to, 0.0), from);
        assert_eq!(from.lerp(to, 1.0), to);
        let middle = from.lerp(to, 0.5);
        assert_eq!(middle.shape.density, 1.5);
        assert_eq!(middle.shape.frame, 2.0);
    }

    #[test]
    fn interaction_channels_and_component_overrides_resolve_independently() {
        let base = Theme::default();
        let button = InteractionStates {
            hover: InteractionStyle::foreground(Color::rgb(1, 2, 3)),
            focus: InteractionStyle::background(Color::rgb(4, 5, 6)),
            active: InteractionStyle::border(Color::rgb(7, 8, 9)),
        };
        let themed = Theme {
            component_interactions: ComponentInteractions {
                button: Some(button),
                ..ComponentInteractions::NONE
            },
            ..base
        };

        assert_eq!(
            themed.interaction_style(InteractionComponent::Button, InteractionState::Hover),
            button.hover
        );
        assert_eq!(
            themed.interaction_style(InteractionComponent::Button, InteractionState::Focus),
            button.focus
        );
        assert_eq!(
            themed.interaction_style(InteractionComponent::Button, InteractionState::Active),
            button.active
        );
        assert_eq!(
            themed.interaction_style(InteractionComponent::RawSurface, InteractionState::Hover,),
            InteractionStyle::NONE,
        );
    }

    #[test]
    fn with_theme_restores_the_ambient_value() {
        let runtime_handle = crate::widgets::Runtime::new();
        #[allow(unused_variables)]
        let runtime = &runtime_handle;
        let original = theme(runtime);
        let alternate = Theme {
            accent: Color::BLACK,
            ..original
        };
        assert_eq!(with_theme(runtime, alternate, || theme(runtime)), alternate);
        assert_eq!(theme(runtime,), original);
    }

    #[test]
    fn provider_scopes_build_and_later_interaction_paint() {
        let runtime_handle = crate::widgets::Runtime::new();
        #[allow(unused_variables)]
        let runtime = &runtime_handle;
        use crate::widgets::{Checkbox, View};
        use schnellui::scene::{Primitive, Scene};

        let outer = Theme::default();
        let scoped = Theme {
            surface: Color::rgb(4, 5, 6),
            accent: Color::rgb(7, 8, 9),
            ..outer
        };
        set_theme(runtime, outer);
        crate::widgets::reset(runtime);
        let mut scene = Scene::new();
        let mut layout = schnellui::layout::LayoutEngine::new();
        let mut text = schnellui::text::TextShaper::new();
        let mut atlas = schnellui::text::GlyphAtlas::new(256, 256);
        let id = {
            let mut ctx = crate::widgets::BuildCtx {
                context: crate::widgets::Context::new(),
                runtime: runtime.clone(),
                scene: &mut scene,
                layout: &mut layout,
                text: &mut text,
                atlas: &mut atlas,
                scale: 1.0,
            };
            Box::new(ThemeProvider::new(scoped, Checkbox::new(false))).build(&mut ctx, None)
        };

        assert_eq!(theme(runtime,), outer);
        // [0] the edge, [1] the box face in the scoped surface
        assert!(matches!(
            scene.paint(id).unwrap().primitives[1],
            Primitive::SolidRect { color, .. } if color == scoped.surface
        ));
        crate::widgets::dispatch_click(runtime, &mut scene, id);
        assert!(matches!(
            scene.paint(id).unwrap().primitives[1],
            Primitive::SolidRect { color, .. } if color == scoped.accent
        ));
    }

    /// Regression: deferred wrapped-text paint mutably borrows the widget
    /// runtime. Scoped theme lookup must use independent storage or this path
    /// panics with "RefCell already mutably borrowed".
    #[test]
    fn scoped_wrapped_text_resolves_theme_during_deferred_paint() {
        let runtime_handle = crate::widgets::Runtime::new();
        #[allow(unused_variables)]
        let runtime = &runtime_handle;
        use crate::widgets::{Text, View, WrapMode};
        use schnellui::scene::{LayoutBox, Primitive, Rect, Scene};

        let scoped = Theme {
            text: Color::rgb(0x12, 0x34, 0x56),
            ..Theme::default()
        };
        crate::widgets::reset(runtime);
        let mut scene = Scene::new();
        let mut layout = schnellui::layout::LayoutEngine::new();
        let mut text = schnellui::text::TextShaper::new();
        let mut atlas = schnellui::text::GlyphAtlas::new(256, 256);
        let id = {
            let mut ctx = crate::widgets::BuildCtx {
                context: crate::widgets::Context::new(),
                runtime: runtime.clone(),
                scene: &mut scene,
                layout: &mut layout,
                text: &mut text,
                atlas: &mut atlas,
                scale: 1.0,
            };
            Box::new(ThemeProvider::new(
                scoped,
                Text::new("wrapped theme regression").wrap(WrapMode::Word),
            ))
            .build(&mut ctx, None)
        };
        let rect = Rect::new(0.0, 0.0, 120.0, 60.0);
        scene.set_layout(
            id,
            LayoutBox {
                rect,
                content: rect,
            },
        );

        crate::widgets::emit_wrapped_paint(runtime, &mut scene, &mut text, &mut atlas);

        assert!(scene.paint(id).unwrap().primitives.iter().any(|primitive| {
            matches!(
                primitive,
                Primitive::GlyphQuad { color, .. } if *color == scoped.text
            )
        }));
    }

    /// Nested providers resolve the nearest theme, and a provider over a large
    /// subtree stores the theme once, not once per node.
    #[test]
    fn nested_providers_resolve_the_nearest_theme_and_store_one_copy_each() {
        let runtime_handle = crate::widgets::Runtime::new();
        let runtime = &runtime_handle;
        use crate::widgets::{Column, Text};
        use schnellui::layout::LayoutEngine;
        use schnellui::scene::Scene;

        let outer = Theme {
            text: Color::rgb(1, 1, 1),
            ..Theme::default()
        };
        let inner = Theme {
            text: Color::rgb(2, 2, 2),
            ..Theme::default()
        };
        crate::widgets::reset(runtime);
        let mut scene = Scene::new();
        let mut layout = LayoutEngine::new();
        let mut text = schnellui::text::TextShaper::new();
        let mut atlas = schnellui::text::GlyphAtlas::new(256, 256);
        let mut column = Column::new();
        for _ in 0..1000 {
            column = column.child(Text::new("x"));
        }
        let column = column.child(ThemeProvider::new(inner, Text::new("inner")));
        let root = {
            let mut ctx = crate::widgets::BuildCtx {
                context: crate::widgets::Context::new(),
                runtime: runtime.clone(),
                scene: &mut scene,
                layout: &mut layout,
                text: &mut text,
                atlas: &mut atlas,
                scale: 1.0,
            };
            Box::new(ThemeProvider::new(outer, column)).build(&mut ctx, None)
        };

        let children = scene.node(root).unwrap().children.clone();
        assert_eq!(children.len(), 1001);
        assert_eq!(theme_for(runtime, root), outer);
        assert_eq!(theme_for(runtime, children[0]), outer);
        assert_eq!(theme_for(runtime, children[1000]), inner);
        let (themes, nodes) = scoped_theme_counts(runtime);
        assert_eq!(themes, 2, "one stored theme per provider, not per node");
        assert!(nodes >= 1002);

        // Purging the inner node releases its entry once nothing refers to it.
        forget_node_theme(runtime, children[1000]);
        assert_eq!(scoped_theme_counts(runtime).0, 1);
        assert_eq!(theme_for(runtime, children[1000]), Theme::default());
    }

    /// Directly nested providers return the same root; the outer one must not
    /// strand an unreferenced slot on each rebuild.
    #[test]
    fn directly_nested_providers_do_not_leak_theme_slots() {
        let runtime_handle = crate::widgets::Runtime::new();
        let runtime = &runtime_handle;
        use crate::widgets::Text;
        use schnellui::layout::LayoutEngine;
        use schnellui::scene::Scene;

        let outer = Theme {
            text: Color::rgb(1, 1, 1),
            ..Theme::default()
        };
        let inner = Theme {
            text: Color::rgb(2, 2, 2),
            ..Theme::default()
        };
        crate::widgets::reset(runtime);
        let mut scene = Scene::new();
        let mut layout = LayoutEngine::new();
        let mut text = schnellui::text::TextShaper::new();
        let mut atlas = schnellui::text::GlyphAtlas::new(256, 256);
        for _ in 0..5 {
            let root = {
                let mut ctx = crate::widgets::BuildCtx {
                    context: crate::widgets::Context::new(),
                    runtime: runtime.clone(),
                    scene: &mut scene,
                    layout: &mut layout,
                    text: &mut text,
                    atlas: &mut atlas,
                    scale: 1.0,
                };
                Box::new(ThemeProvider::new(
                    outer,
                    ThemeProvider::new(inner, Text::new("x")),
                ))
                .build(&mut ctx, None)
            };
            assert_eq!(theme_for(runtime, root), inner);
            assert_eq!(scoped_theme_slots(runtime), 1);
            forget_node_theme(runtime, root);
            assert_eq!(scoped_theme_counts(runtime).0, 0);
        }
        assert_eq!(scoped_theme_slots(runtime), 1);
    }
}
