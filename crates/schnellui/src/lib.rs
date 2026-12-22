//! # schnellui
//!
//! The umbrella crate (SOUL §8): re-exports the pillars and provides [`App`] — the
//! one-shot, headless application object the screenshotter examples drive
//! (SOUL §7). `App::mount(root)` builds the retained tree once; `App::frame()` runs
//! the **pull → layout → paint → a11y** pass order over the dirty sets (SOUL §8.1);
//! and the introspection surface (`set_signal`, `render_to_png`, `dump_a11y`,
//! `dispatch_action`) is what makes the framework legible to an AI agent
//! (Directive #5, §7).

// Clippy 1.97 reports every `thread_local!` on Android as non-const, including
// the ones that already use `const { .. }`. The expansion for Android targets
// hides the const block from the lint. The initialisers are const, so the
// lint is off there.
#![cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]

// The `view!` macro and the merged pillar modules address this crate by name
// (`::schnellui::…`), exactly as downstream applications do. Declaring the crate
// under its own name keeps those absolute paths resolvable from inside.
extern crate self as schnellui;

// Text engine. `parley-0-13` (default) wins when both features are on; the
// `parley-0-11` feature exists for apps that also link Servo 0.8 or 0.9, whose ICU 2.1
// pin rules out parley 0.12 and later.
#[cfg(not(any(feature = "parley-0-13", feature = "parley-0-11")))]
compile_error!(
    "schnellui needs a text engine: enable the `parley-0-13` (default) or `parley-0-11` feature"
);
#[cfg(all(feature = "parley-0-11", not(feature = "parley-0-13")))]
extern crate parley_0_11 as parley;

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

mod app_hot_reload;
mod bindings;
// Tests and fuzzers also drive the window handlers in process. Only a
// debug-enabled build may start a listener or write interaction traces.
const LIVE_DEBUG: bool = cfg!(any(
    test,
    all(debug_assertions, feature = "debug"),
    feature = "debug-instrumentation"
));
#[cfg(any(
    test,
    feature = "fuzzing",
    all(debug_assertions, feature = "debug"),
    feature = "debug-instrumentation"
))]
mod debug_server;
pub mod interaction_debug;
mod remount;
mod state;
mod structural_update;

pub use interaction_debug::{InteractionTrace, Remount};
pub use state::State;
pub use structural_update::{MissingSubtreeTarget, SubtreeReplacement, WindowUpdate};

pub mod a11y;
pub mod charts;
pub mod icons;
pub mod layout;
/// Locale negotiation and application-owned message catalogs.
pub mod localization;
pub mod motion;
pub mod platform;
#[cfg(feature = "render-android")]
pub mod render_android;
#[cfg(feature = "render-html")]
pub mod render_html;
pub mod render_soft;
pub mod render_wgpu;
/// WebGPU presentation, named after the backend it drives. Also exported as
/// [`render`] (the historical name for this pillar).
pub use render_wgpu as render;
pub mod scene;
pub mod signal;
pub mod store;
pub mod template;
pub mod testing;
pub mod text;
pub mod theme;
pub mod widgets;

pub use platform::ColorScheme;
pub use store::{Selector, Store};

/// The `view!` macro (SOUL §3.3).
pub use schnellui_macro::view;

/// Exact platform-independent key identity types used by [`RawKeyEvent`].
/// Applications do not need a separate direct winit dependency to match them.
pub mod raw_keyboard {
    pub use winit::keyboard::{
        Key, KeyCode, KeyLocation, NamedKey, NativeKey, NativeKeyCode, PhysicalKey,
    };
}

use schnellui::layout::LayoutEngine;
use schnellui::render_soft::SoftRenderer;
use schnellui::render_wgpu::{Backend, Renderer, RendererError, SurfaceRenderer};
use schnellui::scene::{Color, Point, Scene, Size, WidgetId, WidgetKind};
use schnellui::template::{DriveAction, Template};
use schnellui::text::{GlyphAtlas, TextShaper};
use schnellui::widgets::{BuildCtx, Theme, View};

pub use schnellui::widgets::Context;
pub use windowed::{RedrawSignal, WindowRequest};

/// One wheel notch of vertical scroll, in logical pixels (SOUL §3.2 scroll). Both an
/// inbound AccessKit `ScrollUp`/`ScrollDown` action ([`App::dispatch_action`]) and a
/// mouse-wheel `LineDelta` notch (windowed mode) move the viewport by this much.
const SCROLL_STEP: f32 = 48.0;

/// How a themed application chooses its root design system.
// Boxing the `System` themes would shrink the enum, but `ThemeMode` is `Copy`
// and passed by value throughout the app API; the inline pair stays.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThemeMode {
    /// Always use this theme.
    Fixed(Theme),
    /// Follow the native window's light/dark appearance.
    ///
    /// Headless applications and platforms that cannot report an appearance use
    /// `light`. Native `ThemeChanged` events switch to the corresponding theme.
    System { light: Theme, dark: Theme },
}

impl ThemeMode {
    pub const fn system(light: Theme, dark: Theme) -> ThemeMode {
        ThemeMode::System { light, dark }
    }

    fn resolve(self, scheme: ColorScheme) -> Theme {
        match self {
            ThemeMode::Fixed(theme) => theme,
            ThemeMode::System { light, dark } => match scheme {
                ColorScheme::Light => light,
                ColorScheme::Dark => dark,
            },
        }
    }
}

impl From<Theme> for ThemeMode {
    fn from(theme: Theme) -> Self {
        ThemeMode::Fixed(theme)
    }
}

#[derive(Clone, Copy, Debug)]
struct ActiveThemeTransition {
    from: Theme,
    to: Theme,
    started: Instant,
    duration: Duration,
}

/// A test-injectable value routed through the test-signal registry (SOUL §7 —
/// `App::set_signal`). Covers the scalar types scenarios drive.
#[derive(Clone, Debug, PartialEq)]
pub enum TestValue {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
}

impl From<i32> for TestValue {
    fn from(v: i32) -> Self {
        TestValue::Int(v as i64)
    }
}
impl From<i64> for TestValue {
    fn from(v: i64) -> Self {
        TestValue::Int(v)
    }
}
impl From<f64> for TestValue {
    fn from(v: f64) -> Self {
        TestValue::Float(v)
    }
}
impl From<bool> for TestValue {
    fn from(v: bool) -> Self {
        TestValue::Bool(v)
    }
}
impl From<&str> for TestValue {
    fn from(v: &str) -> Self {
        TestValue::Text(v.to_string())
    }
}
impl From<String> for TestValue {
    fn from(v: String) -> Self {
        TestValue::Text(v)
    }
}

/// A registered test-signal setter: applies an injected [`TestValue`] to a signal
/// via its typed `set` (SOUL §7).
type TestSetter = Box<dyn FnMut(TestValue) + 'static>;

/// A key a [`Shortcut`] can name: a character, or one of the keys that have no
/// character of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortcutKey {
    /// A character key. Letters match case-insensitively.
    Char(char),
    /// A function key, `F(1)` to `F(24)`. Other numbers name no key.
    F(u8),
    Space,
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
    PrintScreen,
    MediaPlayPause,
    MediaStop,
    MediaNext,
    MediaPrevious,
    VolumeUp,
    VolumeDown,
    VolumeMute,
}

impl ShortcutKey {
    /// The key a window's keyboard event names, for the keys no widget uses for
    /// editing or navigation: function, insert, print screen and media keys.
    /// In-app dispatch of the others goes through the widgets' own key paths.
    pub(crate) fn from_window_key(key: &winit::keyboard::NamedKey) -> Option<Self> {
        use winit::keyboard::NamedKey as N;
        Some(match key {
            N::F1 => Self::F(1),
            N::F2 => Self::F(2),
            N::F3 => Self::F(3),
            N::F4 => Self::F(4),
            N::F5 => Self::F(5),
            N::F6 => Self::F(6),
            N::F7 => Self::F(7),
            N::F8 => Self::F(8),
            N::F9 => Self::F(9),
            N::F10 => Self::F(10),
            N::F11 => Self::F(11),
            N::F12 => Self::F(12),
            N::F13 => Self::F(13),
            N::F14 => Self::F(14),
            N::F15 => Self::F(15),
            N::F16 => Self::F(16),
            N::F17 => Self::F(17),
            N::F18 => Self::F(18),
            N::F19 => Self::F(19),
            N::F20 => Self::F(20),
            N::F21 => Self::F(21),
            N::F22 => Self::F(22),
            N::F23 => Self::F(23),
            N::F24 => Self::F(24),
            N::Insert => Self::Insert,
            N::PrintScreen => Self::PrintScreen,
            N::MediaPlayPause => Self::MediaPlayPause,
            N::MediaStop => Self::MediaStop,
            N::MediaTrackNext => Self::MediaNext,
            N::MediaTrackPrevious => Self::MediaPrevious,
            N::AudioVolumeUp => Self::VolumeUp,
            N::AudioVolumeDown => Self::VolumeDown,
            N::AudioVolumeMute => Self::VolumeMute,
            _ => return None,
        })
    }
}

/// A platform-independent application keyboard shortcut.
///
/// `command` is the platform's primary command modifier: Ctrl on Linux and
/// Windows, and Cmd on macOS. Character keys are matched case-insensitively;
/// callers use [`Shortcut::command`] for the common single-modifier form and
/// [`Shortcut::key`] for keys without a character, such as F5 or Space.
///
/// [`App::register_shortcut`] fires for the character keys and for function,
/// insert, print screen and media keys. Global shortcuts accept every
/// [`ShortcutKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    key: ShortcutKey,
    command: bool,
    shift: bool,
    alt: bool,
}

impl Shortcut {
    /// Creates a shortcut from a character and resolved platform-independent
    /// modifiers.
    pub const fn new(key: char, command: bool, shift: bool, alt: bool) -> Self {
        Self::key(ShortcutKey::Char(key), command, shift, alt)
    }

    /// Creates a shortcut from any [`ShortcutKey`] and resolved
    /// platform-independent modifiers.
    pub const fn key(key: ShortcutKey, command: bool, shift: bool, alt: bool) -> Self {
        Self {
            key,
            command,
            shift,
            alt,
        }
    }

    /// Creates a shortcut using only the platform command modifier.
    pub const fn command(key: char) -> Self {
        Self::new(key, true, false, false)
    }

    /// The key this shortcut names.
    pub const fn logical_key(&self) -> ShortcutKey {
        self.key
    }

    /// Whether the platform command modifier is part of the chord.
    pub const fn uses_command(&self) -> bool {
        self.command
    }

    /// Whether Shift is part of the chord.
    pub const fn uses_shift(&self) -> bool {
        self.shift
    }

    /// Whether Alt (Option on macOS) is part of the chord.
    pub const fn uses_alt(&self) -> bool {
        self.alt
    }

    fn normalized(mut self) -> Self {
        if let ShortcutKey::Char(c) = self.key {
            self.key = ShortcutKey::Char(c.to_ascii_lowercase());
        }
        self
    }
}

/// A step back or forward through an application's own history, which the
/// mouse's back and forward buttons and the keyboard's browser keys ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Navigation {
    Back,
    Forward,
}

type ShortcutHandler = Box<dyn FnMut() -> bool + 'static>;
/// What Escape does when no drag, menu, list or dialog took it. Returns whether it acted.
type EscapeHandler = Box<dyn FnMut() -> bool + 'static>;
type NavigationHandler = Box<dyn FnMut(Navigation) -> bool + 'static>;
type FocusedKeyHandler = Box<dyn for<'a> FnMut(UiKey<'a>) -> bool + 'static>;
type FocusedInputHandler = Box<dyn FnMut(FocusedInputEvent) -> FocusedInputResult + 'static>;
type CursorProvider = Box<dyn Fn() -> widgets::CursorIcon + 'static>;

struct FocusedKeyBinding {
    role: u16,
    name: Option<String>,
    handler: FocusedKeyHandler,
}

struct FocusedInputBinding {
    role: u16,
    name: Option<String>,
    handler: FocusedInputHandler,
}

/// A resolved pointer hit and the scene state it is valid for: the same position,
/// structure and geometry, and no paint mutation since it was taken.
#[derive(Clone, Copy)]
struct PointerHit {
    point: scene::Point,
    key: scene::SceneRenderKey,
    paint_epoch: u64,
    hit: Option<scene::WidgetId>,
}

struct CursorBinding {
    widget: WidgetId,
    provider: CursorProvider,
}

/// A cursor provider for whichever widget has `role` and `name`, found again
/// on every query, so it outlives remounts and subtree replacement the way a
/// focused input handler does.
struct NamedCursorBinding {
    role: u16,
    name: Option<String>,
    provider: CursorProvider,
}

/// Keyboard modifier state attached to raw focused input events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RawModifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub super_key: bool,
}

/// Whether a raw key or pointer button is being pressed or released.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RawInputState {
    Pressed,
    Released,
}

/// A lossless, owned keyboard event for focused surfaces such as terminals.
///
/// The key identity types are winit's platform-independent keyboard types. This
/// preserves named, function, keypad, native and unidentified keys without
/// forcing SchnellUI to maintain a second, inevitably incomplete key-code enum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawKeyEvent {
    pub logical_key: winit::keyboard::Key,
    pub physical_key: winit::keyboard::PhysicalKey,
    pub key_without_modifiers: winit::keyboard::Key,
    pub location: winit::keyboard::KeyLocation,
    pub modifiers: RawModifiers,
    pub state: RawInputState,
    /// `true` only for an auto-repeated press. Releases are never repeats.
    pub repeat: bool,
    /// Text produced by the key according to the active layout.
    pub text: Option<String>,
    /// Text produced with every modifier applied, including Ctrl/Alt.
    pub text_with_all_modifiers: Option<String>,
}

/// A mouse button in a raw focused pointer event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RawPointerButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
    Other(u16),
}

/// Native wheel units. Pixel values have already been converted to logical
/// pixels; line values retain the platform's row/notch units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RawWheelDelta {
    Lines { x: f32, y: f32 },
    Pixels { x: f32, y: f32 },
}

/// The pointer action carried by a [`RawPointerEvent`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RawPointerAction {
    Move,
    /// The pointer left the surface, for another widget or out of the
    /// window, without a button held. Sent once, so a surface that draws
    /// its own hover can clear it.
    Leave,
    Button {
        button: RawPointerButton,
        state: RawInputState,
    },
    Wheel(RawWheelDelta),
}

/// Pointer input offered to the focused raw surface.
///
/// `position` is relative to the focused widget's top-left corner, while
/// `window_position` is in SchnellUI logical window coordinates. A captured
/// drag may report a local position outside the widget bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawPointerEvent {
    pub position: Point,
    pub window_position: Point,
    pub modifiers: RawModifiers,
    pub action: RawPointerAction,
}

/// Focus transitions delivered to a raw focused surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RawFocusEvent {
    WidgetGained,
    WidgetLost,
    WindowGained,
    WindowLost,
}

/// Input-method-editor state for composed/international text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RawImeEvent {
    Enabled,
    Disabled,
    Preedit {
        text: String,
        cursor: Option<(usize, usize)>,
    },
    Commit(String),
}

/// What the focused field asks the input method for. The native host passes
/// it to the window, so an on-screen keyboard or input method can stop
/// predicting, learning or showing the text of a password.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ImePurpose {
    /// Ordinary text.
    #[default]
    Normal,
    /// A password field: the input method should not remember or suggest it.
    Password,
}

/// Clipboard operation offered to a focused raw surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusedClipboardEvent {
    /// Request the surface's currently selected text.
    Copy,
    /// Paste native clipboard text into the surface.
    Paste(String),
    /// Paste the native clipboard's image; offered when it holds no text.
    PasteImage(platform::ClipboardImage),
}

/// Complete low-level input stream for a focused application-defined surface.
#[derive(Clone, Debug, PartialEq)]
pub enum FocusedInputEvent {
    Key(RawKeyEvent),
    Pointer(RawPointerEvent),
    Focus(RawFocusEvent),
    Ime(RawImeEvent),
    Clipboard(FocusedClipboardEvent),
}

/// Result of handling a [`FocusedInputEvent`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FocusedInputResult {
    #[default]
    Ignored,
    Handled,
    /// Handles a copy request and asks the native host to own this text.
    CopyText(String),
}

impl FocusedInputResult {
    pub fn is_handled(&self) -> bool {
        !matches!(self, Self::Ignored)
    }
}

/// One UI key press with its modifiers already resolved by the caller — the
/// windowing-toolkit-agnostic keyboard event [`App::dispatch_key`] routes with
/// **standard browser semantics** (SOUL §6.3). The windowed loop translates winit
/// `KeyEvent`s into this; tests and agents construct it directly (Directive #5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiKey<'a> {
    /// Tab / Shift+Tab — walk the a11y tab order.
    Tab {
        shift: bool,
    },
    Enter,
    Space {
        shift: bool,
    },
    Backspace,
    Delete,
    Left {
        shift: bool,
        ctrl: bool,
    },
    Right {
        shift: bool,
        ctrl: bool,
    },
    Up {
        shift: bool,
    },
    Down {
        shift: bool,
    },
    /// `ctrl` jumps to the start of a text area's document; elsewhere it is
    /// ignored.
    Home {
        shift: bool,
        ctrl: bool,
    },
    /// `ctrl` jumps to the end of a text area's document; elsewhere it is
    /// ignored.
    End {
        shift: bool,
        ctrl: bool,
    },
    PageUp,
    PageDown,
    /// Dismisses the top-most dismissible dialog.
    Escape,
    /// The platform select-all command (Ctrl+A, or Cmd+A on macOS).
    SelectAll,
    /// The platform undo command (Ctrl+Z, or Cmd+Z on macOS) in a focused editable.
    Undo,
    /// The platform redo command (Ctrl+Shift+Z or Ctrl+Y; Cmd on macOS).
    Redo,
    /// A control-modified ASCII character, used by raw keyboard surfaces such
    /// as terminal emulators (for example Ctrl+C → ETX).
    Control(char),
    /// Typed text (layout- and shift-resolved, never control characters).
    Char(&'a str),
}

/// A keyboard Home/End pins a scroll viewport to its start/end: a delta so large
/// [`dispatch_scroll`](widgets::dispatch_scroll)'s clamp lands exactly on the
/// boundary.
const SCROLL_TO_END: f32 = f32::MAX / 2.0;

/// The headless application (SOUL §7). Owns the retained scene, the layout/text
/// engines, the glyph atlas, an optional GPU renderer, and the test-signal
/// registry. Constructed empty via [`App::new`] or with a mounted root via
/// [`App::mount`].
pub struct App {
    /// The smallest logical size the native window may be resized to, when the app sets
    /// one: below it the app's layout no longer fits.
    min_window: Option<(f32, f32)>,
    context: Context,
    /// Non-`Send` retained widget behavior owned and dispatched by this app.
    widgets: schnellui::widgets::Runtime,
    scene: Scene,
    layout: LayoutEngine,
    text: TextShaper,
    atlas: GlyphAtlas,
    renderer: Option<app_render::HeadlessRenderer>,
    /// The renderer [`App::render_rgba8`] and the native window draw with.
    backend: Backend,
    hot_reload: Option<app_hot_reload::HotReloadState>,
    /// name → setter, populated by widgets/scenarios so an agent can drive state
    /// by name (SOUL §7, `--assert`/`--scenario`).
    test_registry: rustc_hash::FxHashMap<String, TestSetter>,
    /// Application commands keyed by a platform-independent chord. The native
    /// host resolves winit modifiers before dispatch; headless tests can drive
    /// the same path directly.
    shortcut_registry: HashMap<Shortcut, ShortcutHandler>,
    /// System-wide shortcuts, their handlers and the platform session the
    /// native window host keeps for them.
    global_shortcuts: app_global_shortcuts::GlobalShortcutRegistry,
    /// The system menu bar the app asked for, its handlers and the platform
    /// menu the native window host keeps for it.
    global_menu: app_global_menu::GlobalMenuRegistry,
    /// The tray icon the app asked for, its handler, the platform icon the
    /// native window host keeps for it and the window policy that goes with it.
    tray: app_tray::TrayRegistry,
    jump_list: app_jump_list::JumpListRegistry,
    /// The handler for files dragged in from the file manager.
    file_drop: app_file_drop::FileDropRegistry,
    /// The controller for secondary native windows and the handler that runs
    /// after one closed.
    windows: app_windows::WindowsRegistry,
    /// What the mouse's back and forward buttons do where no raw surface
    /// takes them.
    navigation_handler: Option<NavigationHandler>,
    /// What Escape does once no drag, menu, list or dialog took it.
    escape_handler: Option<EscapeHandler>,
    /// Raw key handlers scoped to a focused semantic surface. Applications use
    /// this for controls such as terminal emulators that consume keyboard input
    /// directly instead of editing through a text-input widget.
    focused_key_bindings: Vec<FocusedKeyBinding>,
    /// Full-fidelity input handlers for focused raw surfaces. Unlike the
    /// compatibility key handlers above, these receive releases, pointer,
    /// focus, IME and clipboard events.
    focused_input_bindings: Vec<FocusedInputBinding>,
    /// The raw surface the last hover move went to, which hears
    /// [`RawPointerAction::Leave`] when the pointer moves off it.
    hover_surface: Option<scene::WidgetId>,
    /// Dynamic cursor sources for application-defined surfaces such as embedded
    /// browser and terminal viewports. Bindings are scoped to one mounted subtree.
    cursor_bindings: Vec<CursorBinding>,
    named_cursor_bindings: Vec<NamedCursorBinding>,
    /// logical viewport (SOUL §7.3 fixed viewport).
    size: Size,
    /// logical→physical scale (SOUL §7.1 `--scale`). Text is shaped/rasterized at
    /// `size_px * scale`; the PNG target is `width*scale × height*scale` physical
    /// pixels. `1.0` for the standard deterministic shot (SOUL §7.3).
    scale: f32,
    /// the fixed background clear color the renderer paints under the scene
    /// (SOUL §7.3). Defaults to opaque white so black text is legible.
    clear: Color,
    /// Whether [`App::set_clear_color`] chose `clear`. A remount hook that never
    /// chose one keeps the running app's.
    clear_explicit: bool,
    /// injected logical clock; always 0 for deterministic shots (SOUL §7.3).
    now: u64,
    /// whether a layout pass has run at least once (so `frame` lays out on first
    /// frame even with no layout-dirty entry — mount precedes the first layout).
    laid_out: bool,
    /// [`Scene::layout_epoch`] when layout last ran. The layout-dirty list outlives
    /// a settle (the host retires it after presenting), so a second settle in the
    /// same frame compares epochs instead of re-running layout for stale entries.
    layout_consumed_epoch: u64,
    /// Layout passes run since mount; a diagnostic for tests and tooling.
    layout_runs: u64,
    /// The hit resolved by the last [`App::update_pointer_proximity`], so the
    /// cursor lookup for the same pointer position reuses it.
    pointer_hit: std::cell::Cell<Option<PointerHit>>,
    /// Where the pointer rested when the keyboard last moved a highlight
    /// ([`App::hold_pointer_hover`]). Until the pointer leaves that point, it
    /// lights nothing, so a list never shows a stale hover beside the row the
    /// keys picked.
    hover_hold: std::cell::Cell<Option<scene::Point>>,
    /// reactive paint bindings: `(node, || -> Color)`. Each runs under a tracked
    /// subscription, so a frame evaluates only the bindings whose signals changed
    /// (a clean frame calls none); each writes ONE node's fill via `scene.set_color` (PAINT-only,
    /// idempotent). Because the closure only reads `Copy` signal values and returns a
    /// `Copy` `Color`, and `set_color` mutates columns in place, a steady-state frame
    /// over these bindings allocates **nothing** — the literal-zero `rerender_1_signal`
    /// path of the covenant (SOUL §1, §4.1), the non-text sibling of the widgets'
    /// dynamic-text slots (the budgeted `text_edit` path).
    paint_bindings: bindings::PaintBindings,
    /// Reconstructs a themed retained tree. Present only for `mount_themed*`;
    /// ordinary one-shot mounts keep their original zero-overhead lifecycle.
    theme_factory: Option<Box<dyn FnMut() -> Box<dyn View>>>,
    theme_mode: ThemeMode,
    color_scheme: ColorScheme,
    /// Told every platform color scheme [`App::apply_color_scheme`] receives, whatever the
    /// theme mode does with it.
    color_scheme_observer: Option<Box<dyn FnMut(ColorScheme)>>,
    window_focus_observer: Option<Box<dyn FnMut(bool)>>,
    active_theme: Theme,
    theme_transition_duration: Duration,
    theme_transition: Option<ActiveThemeTransition>,
    /// A context menu that was open on a control when the tree was rebuilt.
    /// The menu places itself on laid-out geometry, so it reopens after the
    /// replacement's first layout.
    reopen_context_menu: Option<ReopenMenu>,
    /// Set while [`App::settle_frame`] runs, so focus that moves inside it
    /// does not start another frame.
    settling: bool,
    /// The window changed size under an open context menu: the next laid-out
    /// frame places the menu again inside the new window.
    refit_context_menu: bool,
    /// The open modal dialogs, lowest first, each with the control that had
    /// focus when it opened. Closing a modal returns focus there. Widget ids
    /// are remapped through the counterpart map on every remount.
    modal_openers: Vec<ModalOpener>,
    /// Whether the last input was the keyboard (a key, a keyboard focus move) rather than a
    /// pointer press. A closing window or modal hands focus back with the ring shown only
    /// when the keyboard closed it, whatever the ring did when it opened.
    keyboard_modality: bool,
    /// The docked regions that returned focus on Escape, each with the control that had focus
    /// when the region appeared.
    region_returns: Vec<RegionReturn>,
    /// The dialog panel the last left press landed in, `None` when it landed
    /// outside every dialog. A press on a window's body takes focus off every
    /// control, so this is what tells a closing window that focus was nowhere
    /// because the user was working in it.
    pressed_dialog: Option<WidgetId>,
    /// A content drag that was moving when the tree was rebuilt: the point
    /// to find its drop target at again after the replacement's first layout.
    redrive_content_drag: Option<scene::Point>,
    theme_binding: Option<bindings::ThemeBinding>,
    /// The theme binding rebuilt the tree in a frame and the host has not yet
    /// reconnected its renderer to the new tree ([`App::take_theme_binding_rebuild`]).
    theme_binding_rebuilt: bool,
    /// Whether motion is allowed by the host platform's accessibility preference.
    /// Headless/custom hosts default to `true` and can update this through
    /// [`App::apply_reduced_motion`]; the built-in window host does so automatically.
    animations_enabled: bool,
    /// Whether the native host should continuously request frames. Streaming
    /// surfaces such as terminals use this to present data arriving on worker
    /// threads without coupling those threads to winit.
    continuous_redraw: bool,
    /// Whether Escape closes the native window when no context menu or dialog
    /// takes it. Off by default, so applications see the key; the examples
    /// turn it on with [`App::set_escape_exits`].
    escape_exits: bool,
    /// Optional paced native redraw used by embedders that need periodic polling
    /// without presenting at the monitor refresh rate while idle.
    redraw_interval: Option<Duration>,
    /// Called by the native host for every pointer, touch, key or IME event, before the app
    /// handles it. See [`App::set_input_observer`].
    input_observer: Option<Box<dyn FnMut()>>,
    /// Called once when the native window exists, with its Win32 handle. See
    /// [`App::set_native_window_observer`].
    native_window_observer: Option<Box<dyn FnMut(isize)>>,
    /// Thread-safe native wake handle. It is inert for headless applications and
    /// connected to the winit proxy when a window starts.
    redraw_signal: RedrawSignal,
    /// A Cut, Copy or Paste picked from a context menu. The clipboard belongs
    /// to the host, so every host drains this after it dispatches input
    /// ([`App::take_pending_clipboard`]).
    pending_clipboard: Option<widgets::ContextMenuActivation>,
    /// Optional native window-title source for dynamic application metadata
    /// such as an OSC 0/2 terminal title.
    window_title_provider: Option<Box<dyn FnMut() -> String + 'static>>,
    /// Whether the native window wears the system's title bar and border,
    /// polled on redraw. `None` keeps them.
    window_decorations: Option<Box<dyn FnMut() -> bool + 'static>>,
    /// Where a primary press on a window without the system frame moves the
    /// window, in logical px. `None` has no such place.
    window_move_area: Option<Box<dyn FnMut(scene::Point) -> bool + 'static>>,
    /// Explicit native interaction tracing configuration. The window host also
    /// accepts `SCHNELLUI_INTERACTION_TRACE` when this is absent.
    interaction_trace: Option<InteractionTrace>,
}

#[derive(Clone, Debug)]
struct DialogGeometry {
    panel: WidgetId,
    reference: Option<scene::ComponentRef>,
    role: u16,
    name: Option<String>,
    anchor: Option<Point>,
    width: Option<f32>,
    height: Option<f32>,
}

/// A context menu to open again after a rebuild, as it was.
#[derive(Clone, Copy, Debug)]
struct ReopenMenu {
    /// The counterpart of the control it opened from.
    source: WidgetId,
    /// The rect it hangs from, in window coordinates.
    anchor: scene::Rect,
    /// Whether it offered Paste.
    can_paste: bool,
    /// The counterpart of the control focus goes back to when it closes.
    opener: Option<WidgetId>,
    /// The enabled row that held focus, counted from the top.
    row: Option<usize>,
}

/// A modal dialog panel and the control focused when it opened.
#[derive(Clone, Copy, Debug)]
struct ModalOpener {
    panel: WidgetId,
    opener: WidgetId,
}

/// Where focus was before a docked region was replaced.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RegionFocus {
    pub(crate) outside: Option<(WidgetId, bool)>,
    pub(crate) inside: bool,
}

/// A docked region (see [`SubtreeReplacement::with_escape_return`]) and the control that had
/// focus when it appeared.
#[derive(Clone, Copy, Debug)]
struct RegionReturn {
    region: scene::ComponentRef,
    opener: Option<WidgetId>,
    ring_visible: bool,
    /// Where Escape goes when the opener is gone.
    fallback: Option<scene::ComponentRef>,
}

#[derive(Clone, Copy, Debug)]
struct RemountFocus {
    target: WidgetId,
    ring_visible: bool,
}

fn owning_combo_trigger(scene: &Scene, option: WidgetId) -> Option<WidgetId> {
    let mut ancestor = scene.node(option).and_then(|node| node.parent);
    while let Some(id) = ancestor {
        if let Some(trigger) = scene.node(id).and_then(|node| {
            node.children.iter().copied().find(|child| {
                scene.a11y(*child).is_some_and(|semantics| {
                    a11y::Role::from_u16(semantics.role) == a11y::Role::ComboBox
                })
            })
        }) {
            return Some(trigger);
        }
        ancestor = scene.node(id).and_then(|node| node.parent);
    }
    None
}

mod app_file_drop;
mod app_global_menu;
mod app_global_shortcuts;
mod app_inherit;
mod app_input;
mod app_interaction;
mod app_jump_list;
mod app_lifecycle;
mod app_modal_return;
mod app_new;
mod app_render;
mod app_theme;
mod app_tray;
mod app_windows;
pub use app_file_drop::FileDropEvent;
pub use app_jump_list::JumpListController;
pub use app_tray::TrayController;
pub use app_windows::{WindowKey, WindowSpec, WindowsController};
pub use platform::WindowGeometry;
/// Re-export of the AccessKit action types used by [`App::dispatch_action`], so
/// callers need not depend on `accesskit` directly (SOUL §6.3).
pub mod accesskit_action {
    pub use schnellui::a11y::accesskit_reexport::{Action, ActionData, ActionRequest};
}

/// Re-export of the AccessKit tree/id types (SOUL §6.2) so callers can build
/// targets (`to_access_id`) and consume [`App::a11y_tree_update`] without a direct
/// `accesskit` dependency.
pub mod accesskit_reexport {
    pub use schnellui::a11y::accesskit_reexport::*;
}

#[cfg(test)]
mod tests_capture_keys;
#[cfg(test)]
mod tests_close_focus;
#[cfg(test)]
mod tests_core;
#[cfg(test)]
mod tests_cut_labels;
#[cfg(test)]
mod tests_decorations;
#[cfg(test)]
mod tests_disabled_focus;
#[cfg(test)]
mod tests_dropdown_focus;
#[cfg(test)]
mod tests_dropdown_placement;
#[cfg(test)]
mod tests_dropdown_wheel;
#[cfg(test)]
mod tests_explainer;
#[cfg(test)]
mod tests_list_row_focus;
#[cfg(test)]
mod tests_modal_return;
#[cfg(test)]
mod tests_navigation;
#[cfg(test)]
mod tests_pointer_handoff;
#[cfg(test)]
mod tests_pointer_outside;
#[cfg(test)]
mod tests_preedit;
#[cfg(test)]
mod tests_remount;
#[cfg(test)]
mod tests_remount_viewport;
#[cfg(test)]
mod tests_reveal;
#[cfg(test)]
mod tests_rich_links;
#[cfg(test)]
mod tests_scale_factor;
#[cfg(test)]
mod tests_spotlight;
#[cfg(test)]
mod tests_template_adapter;
#[cfg(test)]
mod tests_window_return;
/// Persistent live hosts with reactive redraw scheduling. Native mode translates
/// winit events into the [`App`]'s frame/input path; headless windowed mode drives
/// the same state through debug commands and channel wakes without a display.
/// One-shot headless rendering does not enter either loop.
mod windowed;
