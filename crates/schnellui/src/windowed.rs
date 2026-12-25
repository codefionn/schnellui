use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(
    test,
    feature = "fuzzing",
    all(debug_assertions, feature = "debug"),
    feature = "debug-instrumentation"
))]
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use accesskit_winit::{
    Adapter as AccessKitAdapter, Event as AccessKitEvent, WindowEvent as AccessKitWindowEvent,
};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
#[cfg(not(target_os = "android"))]
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon as WinitCursorIcon, Theme as WinitTheme, Window, WindowId};

use serde_json::{json, Value};

/// Android's winit has no modifier supplement. Soft keyboards report the same
/// key and text with or without modifiers, so the plain fields stand in.
#[cfg(target_os = "android")]
trait KeyEventExtModifierSupplement {
    fn key_without_modifiers(&self) -> Key;
    fn text_with_all_modifiers(&self) -> Option<&str>;
}

#[cfg(target_os = "android")]
impl KeyEventExtModifierSupplement for KeyEvent {
    fn key_without_modifiers(&self) -> Key {
        self.logical_key.clone()
    }

    fn text_with_all_modifiers(&self) -> Option<&str> {
        self.text.as_deref()
    }
}

use crate::platform::{watch_preferences, PreferenceChange, SystemClipboard};
use schnellui::scene::{Point, Size, WidgetId as SceneWidgetId, WidgetKind};
use schnellui::widgets::TextPointerAction;
use schnellui::widgets::{CursorIcon as UiCursorIcon, DragRelease as UiDragRelease};

use super::{
    App, FocusedClipboardEvent, FocusedInputEvent, FocusedInputResult, RawFocusEvent, RawImeEvent,
    RawInputState, RawKeyEvent, RawModifiers, RawPointerAction, RawPointerButton, RawWheelDelta,
    Shortcut, UiKey,
};
#[cfg(any(
    test,
    feature = "fuzzing",
    all(debug_assertions, feature = "debug"),
    feature = "debug-instrumentation"
))]
use crate::debug_server::{
    DebugAction, DebugButton, DebugCommand, DebugDrag, DebugDropFiles, DebugGlobalMenuItem,
    DebugGlobalShortcut, DebugIme, DebugKey, DebugPoint, DebugPress, DebugReply, DebugRequest,
    DebugResize, DebugTarget, DebugTouch, DebugTouchPhase, DebugWheel, DebugWheelUnit,
};
use crate::interaction_debug::InteractionRecorder;
use crate::{Remount, SubtreeReplacement, WindowUpdate};

#[derive(Debug)]
enum PlatformEvent {
    AccessKit(AccessKitEvent),
    ReducedMotionChanged(bool),
    /// A global shortcut backend reported from its own thread.
    GlobalShortcut(crate::platform::GlobalShortcutEvent),
    /// The system menu bar reported a chosen item.
    GlobalMenu(crate::platform::GlobalMenuEvent),
    /// The tray icon reported a click, a chosen entry or a failure.
    Tray(crate::platform::TrayEvent),
    /// The dock menu reported a chosen task, or the jump list a failure.
    JumpList(crate::platform::JumpListEvent),
    /// A later start of the program sent its message.
    Instance(Vec<String>),
    RedrawRequested,
    /// The host asked to bring the window to the front, e.g. after a click on a notification.
    FocusRequested,
    /// The app's own title bar asked the window to minimize, maximize or close.
    Window(WindowRequest),
    #[cfg(any(
        test,
        feature = "fuzzing",
        all(debug_assertions, feature = "debug"),
        feature = "debug-instrumentation"
    ))]
    Debug(DebugRequest),
    /// An event for a secondary window, sent through its own redraw signal.
    ForWindow(crate::WindowKey, Box<PlatformEvent>),
    /// A redraw wake for a secondary window. Unboxed, unlike [`ForWindow`],
    /// because a shared signal written every frame sends one per frame.
    ///
    /// [`ForWindow`]: PlatformEvent::ForWindow
    RedrawWindow(crate::WindowKey),
}

/// A clonable native-window wake handle suitable for PTY and other worker
/// threads. The platform proxy remains encapsulated inside SchnellUI.
#[derive(Default)]
struct RedrawSignalInner {
    wake: Mutex<Option<WakeTarget>>,
    pending: AtomicBool,
    /// How many times `request_focus` was called; tests read it back.
    focus_requests: std::sync::atomic::AtomicUsize,
    /// Whether the window is maximized, as the host last saw it.
    maximized: AtomicBool,
}

/// What an app that draws its own title bar asks of the native window, through
/// [`RedrawSignal::request_window`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowRequest {
    /// Hides the window to the taskbar or dock.
    Minimize,
    /// Maximizes the window, or gives a maximized one its former size back.
    ToggleMaximize,
    /// Closes the window, as the system's close button would. While a tray
    /// icon shows and the app asked for it ([`App::set_close_to_tray`]),
    /// that hides the window instead of ending the app.
    Close,
    /// Opens the window again after it was hidden to the tray or started
    /// hidden, or raises it when it is open.
    Show,
    /// Hides the window to the tray. The window is destroyed and built again
    /// on [`WindowRequest::Show`]; the app keeps running. Ignored while no
    /// tray icon shows, since nothing could bring the window back.
    Hide,
    /// Ends the app, whatever the tray policy says.
    Quit,
}

#[derive(Clone)]
enum WakeTarget {
    Window(EventLoopProxy<PlatformEvent>),
    #[cfg(any(
        test,
        feature = "fuzzing",
        all(debug_assertions, feature = "debug"),
        feature = "debug-instrumentation"
    ))]
    Headless(mpsc::Sender<PlatformEvent>),
    /// A secondary window's wake: the host's own, with the window's key on
    /// every event.
    Child(Box<WakeTarget>, crate::WindowKey),
}

impl WakeTarget {
    fn send(&self, event: PlatformEvent) -> bool {
        match self {
            Self::Window(proxy) => proxy.send_event(event).is_ok(),
            #[cfg(any(
                test,
                feature = "fuzzing",
                all(debug_assertions, feature = "debug"),
                feature = "debug-instrumentation"
            ))]
            Self::Headless(sender) => sender.send(event).is_ok(),
            // The redraw wake is the frequent one, so it goes unboxed.
            Self::Child(host, key) => match event {
                PlatformEvent::RedrawRequested => host.send(PlatformEvent::RedrawWindow(*key)),
                event => host.send(PlatformEvent::ForWindow(*key, Box::new(event))),
            },
        }
    }
}

#[derive(Clone, Default)]
pub struct RedrawSignal(Arc<RedrawSignalInner>);

impl RedrawSignal {
    fn install(&self, proxy: EventLoopProxy<PlatformEvent>) {
        self.install_wake(WakeTarget::Window(proxy));
    }

    #[cfg(any(
        test,
        feature = "fuzzing",
        all(debug_assertions, feature = "debug"),
        feature = "debug-instrumentation"
    ))]
    fn install_headless(&self, sender: mpsc::Sender<PlatformEvent>) {
        self.install_wake(WakeTarget::Headless(sender));
    }

    fn install_wake(&self, wake: WakeTarget) {
        if let Ok(mut installed) = self.0.wake.lock() {
            *installed = Some(wake);
        }
    }

    pub fn request_redraw(&self) {
        if self.0.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut sent = false;
        if let Ok(installed) = self.0.wake.lock() {
            if let Some(wake) = installed.as_ref() {
                sent = wake.send(PlatformEvent::RedrawRequested);
            }
        }
        if !sent {
            self.0.pending.store(false, Ordering::Release);
        }
    }

    /// Asks the window host to raise and focus the window (winit `Window::focus_window`). A
    /// compositor may refuse it, e.g. Wayland without an activation token; then the window
    /// is marked as wanting attention instead. Callable from any thread.
    pub fn request_focus(&self) {
        self.0.focus_requests.fetch_add(1, Ordering::AcqRel);
        if let Ok(installed) = self.0.wake.lock() {
            if let Some(wake) = installed.as_ref() {
                wake.send(PlatformEvent::FocusRequested);
            }
        }
    }

    /// Asks the window host to minimize, maximize, close, show, hide or quit the
    /// window. An app that opens its window without the system frame
    /// ([`App::set_window_decorations`]) calls this from its own buttons, and a
    /// tray menu ([`App::on_tray_event`]) uses `Show` and `Quit`. Callable
    /// from any thread; a headless host only follows `Close` and `Quit`.
    pub fn request_window(&self, request: WindowRequest) {
        if let Ok(installed) = self.0.wake.lock() {
            if let Some(wake) = installed.as_ref() {
                wake.send(PlatformEvent::Window(request));
            }
        }
    }

    /// Whether the window is maximized, as the host last saw it. The host
    /// updates it before the remount hook sees the resize that maximizing
    /// brings, so a view built for the new size can show the restore button.
    pub fn window_maximized(&self) -> bool {
        self.0.maximized.load(Ordering::Acquire)
    }

    fn note_maximized(&self, maximized: bool) {
        self.0.maximized.store(maximized, Ordering::Release);
    }

    /// How many times [`RedrawSignal::request_focus`] was called on this signal or its clones.
    pub fn focus_requests(&self) -> usize {
        self.0.focus_requests.load(Ordering::Acquire)
    }

    /// Marks a controller wake as consumed before the host polls its structural
    /// update. This is deliberately independent of `WindowEvent::RedrawRequested`:
    /// winit may defer compositor paints while a window is occluded, but worker
    /// updates must still be able to enqueue and settle another wake.
    fn acknowledge_controller_wake(&self) {
        self.0.pending.store(false, Ordering::Release);
    }

    /// Drains the structural work associated with one controller wake. Keeping
    /// the acknowledgement and poll adjacent makes their ordering explicit:
    /// work queued during `poll` can always claim a subsequent wake.
    fn drain_controller_wake(&self, poll: impl FnOnce()) {
        self.acknowledge_controller_wake();
        poll();
    }
}

impl From<AccessKitEvent> for PlatformEvent {
    fn from(event: AccessKitEvent) -> Self {
        Self::AccessKit(event)
    }
}

/// Headless commands keep clipboard contents in this host. No system clipboard
/// connection is opened, including for keyboard and context-menu actions.
enum HostClipboard {
    Native(SystemClipboard),
    Memory(Option<String>),
}

impl HostClipboard {
    fn read_text(&mut self) -> Result<String, String> {
        match self {
            Self::Native(clipboard) => clipboard.read_text().map_err(|error| error.to_string()),
            Self::Memory(text) => text.clone().ok_or_else(|| "clipboard is empty".into()),
        }
    }

    fn read_image(&mut self) -> Result<crate::platform::ClipboardImage, String> {
        match self {
            Self::Native(clipboard) => clipboard.read_image().map_err(|error| error.to_string()),
            Self::Memory(_) => Err("clipboard holds no image".into()),
        }
    }

    fn write_text(&mut self, text: String) -> Result<(), String> {
        match self {
            Self::Native(clipboard) => clipboard
                .write_text(text)
                .map_err(|error| error.to_string()),
            Self::Memory(contents) => {
                *contents = Some(text);
                Ok(())
            }
        }
    }
}

pub(crate) const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(500);
pub(crate) const MULTI_CLICK_SLOP: f32 = 5.0;

fn raw_modifiers(
    modifiers: ModifiersState,
    physical_control: bool,
    physical_shift: bool,
) -> RawModifiers {
    RawModifiers {
        shift: modifiers.shift_key() || physical_shift,
        control: modifiers.control_key() || physical_control,
        alt: modifiers.alt_key(),
        super_key: modifiers.super_key(),
    }
}

fn raw_input_state(state: ElementState) -> RawInputState {
    match state {
        ElementState::Pressed => RawInputState::Pressed,
        ElementState::Released => RawInputState::Released,
    }
}

fn debug_label(value: impl std::fmt::Debug) -> String {
    format!("{value:?}").to_ascii_lowercase()
}

fn point_json(point: Point) -> Value {
    json!({ "x": point.x, "y": point.y })
}

/// Where the scene draws `id` in window space: its layout box moved by every
/// ancestor scroll offset and property translation, the position hit testing
/// and the painter agree on. Not cut by clips, so a row scrolled out of view
/// still reports where it would sit.
fn screen_rect(
    scene: &schnellui::scene::Scene,
    id: SceneWidgetId,
) -> Option<schnellui::scene::Rect> {
    let mut rect = scene.layout(id)?.rect;
    let offset = scene.composited_offset(id);
    rect.x += offset.x;
    rect.y += offset.y;
    Some(rect)
}

fn rect_json(rect: schnellui::scene::Rect) -> Value {
    json!({
        "x": rect.x,
        "y": rect.y,
        "width": rect.width,
        "height": rect.height,
    })
}

/// The live accessibility tree with each node's window-space `rect`
/// ([`screen_rect`]), as `GET /v1/tree` serves it.
#[cfg(any(
    test,
    feature = "fuzzing",
    all(debug_assertions, feature = "debug"),
    feature = "debug-instrumentation"
))]
fn debug_tree_json(scene: &schnellui::scene::Scene) -> Value {
    fn add_rects(scene: &schnellui::scene::Scene, value: &mut Value) {
        let Some(object) = value.as_object_mut() else {
            return;
        };
        if let Some(id) = object.get("id").and_then(Value::as_u64) {
            let widget = schnellui::a11y::resolve_target(
                scene,
                schnellui::a11y::accesskit_reexport::NodeId(id),
            );
            if let Some(rect) = widget.and_then(|widget| screen_rect(scene, widget)) {
                object.insert("rect".into(), rect_json(rect));
            }
        }
        if let Some(children) = object.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                add_rects(scene, child);
            }
        }
        if let Some(root) = object.get_mut("root") {
            add_rects(scene, root);
        }
    }

    let mut tree =
        serde_json::to_value(schnellui::a11y::dump_tree(scene)).expect("debug tree serialization");
    add_rects(scene, &mut tree);
    tree
}

fn widget_json(app: &App, id: SceneWidgetId) -> Value {
    let node = app.scene().node(id);
    let a11y = app.scene().a11y(id);
    json!({
        "id": schnellui::a11y::to_access_id(id).0,
        "kind": node.map(|node| debug_label(node.kind)),
        "role": a11y.map(|node| schnellui::a11y::Role::from_u16(node.role).label()),
        "name": a11y.and_then(|node| node.name.as_deref()),
        "value": a11y.and_then(|node| node.value.as_deref()),
        "actions": a11y.map(|node| schnellui::a11y::ActionFlags(node.actions).names()),
        "state": a11y.map(|node| schnellui::a11y::StateFlags(node.state).names()),
        "rect": screen_rect(app.scene(), id).map(rect_json),
    })
}

/// Semantic leaf-to-root hit path at a logical point.
fn hit_path_json(app: &App, point: Point) -> Value {
    let mut path = Vec::new();
    let mut current = schnellui::widgets::hit_test(&app.widgets.clone(), app.scene(), point);
    while let Some(id) = current {
        path.push(widget_json(app, id));
        current = app.scene().node(id).and_then(|node| node.parent);
    }
    Value::Array(path)
}

/// What a window or debug key event contributes to a `key_input` trace record.
pub(crate) struct KeyTrace<'a> {
    pub(crate) state: &'static str,
    pub(crate) repeat: bool,
    pub(crate) shift: bool,
    pub(crate) ctrl: bool,
    pub(crate) alt: bool,
    pub(crate) super_key: bool,
    pub(crate) text: Option<&'a str>,
}

fn focused_json(app: &App) -> Value {
    app.focused_widget()
        .map(|id| widget_json(app, id))
        .unwrap_or(Value::Null)
}

fn window_event_name(event: &WindowEvent) -> &'static str {
    match event {
        WindowEvent::CloseRequested => "close_requested",
        WindowEvent::ModifiersChanged(_) => "modifiers_changed",
        WindowEvent::Focused(_) => "window_focus",
        WindowEvent::ThemeChanged(_) => "theme_changed",
        WindowEvent::KeyboardInput { .. } => "keyboard_input",
        WindowEvent::Ime(_) => "ime",
        WindowEvent::CursorMoved { .. } => "pointer_move",
        WindowEvent::CursorLeft { .. } => "pointer_left",
        WindowEvent::MouseInput { .. } => "pointer_button",
        WindowEvent::MouseWheel { .. } => "pointer_wheel",
        WindowEvent::Touch(_) => "touch",
        WindowEvent::Resized(_) => "resize",
        WindowEvent::RedrawRequested => "redraw",
        _ => "other_window_event",
    }
}

/// The history step a mouse button asks for, if any.
fn pointer_navigation(button: MouseButton) -> Option<crate::Navigation> {
    match button {
        MouseButton::Back => Some(crate::Navigation::Back),
        MouseButton::Forward => Some(crate::Navigation::Forward),
        _ => None,
    }
}

fn raw_pointer_button(button: MouseButton) -> RawPointerButton {
    match button {
        MouseButton::Left => RawPointerButton::Left,
        MouseButton::Right => RawPointerButton::Right,
        MouseButton::Middle => RawPointerButton::Middle,
        MouseButton::Back => RawPointerButton::Back,
        MouseButton::Forward => RawPointerButton::Forward,
        MouseButton::Other(value) => RawPointerButton::Other(value),
    }
}

fn control_letter_from_text(text: Option<&str>) -> Option<char> {
    let mut characters = text?.chars();
    let control = characters.next()?;
    if characters.next().is_some() || !(1..=26).contains(&u32::from(control)) {
        return None;
    }
    char::from_u32(u32::from('a') + u32::from(control) - 1)
}

fn resolve_control_letter(
    modifier_text: Option<&str>,
    logical_text: Option<&str>,
    ctrl: bool,
) -> Option<char> {
    if !ctrl {
        return None;
    }
    control_letter_from_text(modifier_text).or_else(|| {
        let mut characters = logical_text?.chars();
        let character = characters.next()?;
        if characters.next().is_some() {
            return None;
        }
        control_letter_from_text(logical_text).or(Some(character))
    })
}

fn is_shift_key(logical: &Key, physical: PhysicalKey) -> bool {
    matches!(logical, Key::Named(NamedKey::Shift))
        || matches!(
            physical,
            PhysicalKey::Code(KeyCode::ShiftLeft | KeyCode::ShiftRight)
        )
}

fn is_control_key(logical: &Key, physical: PhysicalKey) -> bool {
    matches!(logical, Key::Named(NamedKey::Control))
        || matches!(
            physical,
            PhysicalKey::Code(KeyCode::ControlLeft | KeyCode::ControlRight)
        )
}

fn modifier_text_implies_control(text: Option<&str>, physical: PhysicalKey) -> bool {
    control_letter_from_text(text).is_some()
        && matches!(
            physical,
            PhysicalKey::Code(
                KeyCode::KeyA
                    | KeyCode::KeyB
                    | KeyCode::KeyC
                    | KeyCode::KeyD
                    | KeyCode::KeyE
                    | KeyCode::KeyF
                    | KeyCode::KeyG
                    | KeyCode::KeyH
                    | KeyCode::KeyI
                    | KeyCode::KeyJ
                    | KeyCode::KeyK
                    | KeyCode::KeyL
                    | KeyCode::KeyM
                    | KeyCode::KeyN
                    | KeyCode::KeyO
                    | KeyCode::KeyP
                    | KeyCode::KeyQ
                    | KeyCode::KeyR
                    | KeyCode::KeyS
                    | KeyCode::KeyT
                    | KeyCode::KeyU
                    | KeyCode::KeyV
                    | KeyCode::KeyW
                    | KeyCode::KeyX
                    | KeyCode::KeyY
                    | KeyCode::KeyZ
            )
        )
}

fn special_key_from_physical(key: PhysicalKey, shift: bool, ctrl: bool) -> Option<UiKey<'static>> {
    match key {
        PhysicalKey::Code(KeyCode::Tab) => Some(UiKey::Tab { shift }),
        PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter) => Some(UiKey::Enter),
        PhysicalKey::Code(KeyCode::Space) => Some(UiKey::Space { shift }),
        PhysicalKey::Code(KeyCode::Backspace) => Some(UiKey::Backspace),
        PhysicalKey::Code(KeyCode::Delete) => Some(UiKey::Delete),
        PhysicalKey::Code(KeyCode::ArrowLeft) => Some(UiKey::Left { shift, ctrl }),
        PhysicalKey::Code(KeyCode::ArrowRight) => Some(UiKey::Right { shift, ctrl }),
        PhysicalKey::Code(KeyCode::ArrowUp) => Some(UiKey::Up { shift }),
        PhysicalKey::Code(KeyCode::ArrowDown) => Some(UiKey::Down { shift }),
        PhysicalKey::Code(KeyCode::Home) => Some(UiKey::Home { shift, ctrl }),
        PhysicalKey::Code(KeyCode::End) => Some(UiKey::End { shift, ctrl }),
        PhysicalKey::Code(KeyCode::PageUp) => Some(UiKey::PageUp),
        PhysicalKey::Code(KeyCode::PageDown) => Some(UiKey::PageDown),
        PhysicalKey::Code(KeyCode::Escape) => Some(UiKey::Escape),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct TextClick {
    target: SceneWidgetId,
    position: Point,
    at: Instant,
    count: u8,
}

/// Reads the optional `SCHNELLUI_AUTOCLOSE_MS` deadline (SOUL §8 smoke-test hook).
/// Returns `None` when unset/unparseable, so a real window stays open until the
/// user closes it.
fn autoclose_deadline() -> Option<Instant> {
    std::env::var("SCHNELLUI_AUTOCLOSE_MS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|ms| Instant::now() + Duration::from_millis(ms))
}

const ANIMATION_REDRAW_INTERVAL: Duration = Duration::from_millis(16);

/// Turns an animation source into one immediate frame followed by paced wakes.
/// Calling `request_redraw` unconditionally from every `about_to_wait` callback
/// keeps winit runnable forever and can consume a full core when presentation is
/// not itself blocking on vsync.
fn pace_animation_redraw(
    active: bool,
    now: Instant,
    deadline: &mut Option<Instant>,
) -> (bool, Option<Instant>) {
    if !active {
        *deadline = None;
        return (false, None);
    }
    let due = deadline.is_none_or(|deadline| now >= deadline);
    if due {
        *deadline = Some(now + ANIMATION_REDRAW_INTERVAL);
    }
    (due, *deadline)
}

fn rebase_redraw_after_frame(
    deadline: &mut Option<Instant>,
    interval: Option<Duration>,
    now: Instant,
) {
    if deadline.is_some() {
        *deadline = interval.map(|interval| now + interval);
    }
}

/// Files winit reports one event each, collected until the host's next idle
/// pass so a multi-file drag reaches the app as one event.
#[derive(Default)]
struct FileDropBatch {
    hovered: Vec<std::path::PathBuf>,
    dropped: Vec<std::path::PathBuf>,
    cancelled: bool,
}

impl FileDropBatch {
    fn is_empty(&self) -> bool {
        self.hovered.is_empty() && self.dropped.is_empty() && !self.cancelled
    }
}

/// The winit `ApplicationHandler` (SOUL §8): owns the mounted [`App`], the window,
/// and the surface renderer; it translates window events into the App's frame/input
/// path and schedules reactive redraws.
struct WindowedApp {
    app: App,
    /// Lazily opened system clipboard. Keeping it alive also preserves
    /// clipboard ownership on platforms where the source serves the data.
    clipboard: HostClipboard,
    headless: bool,
    title: String,
    /// Whether the native window wears the system frame, as last applied.
    decorated: bool,
    /// Moving and resizing a window that has no system frame.
    frame: frame::FrameState,
    window: Option<Arc<Window>>,
    renderer: Option<window_renderer::WindowRenderer>,
    /// Whether `resumed` ran once: a window hidden to the tray is not
    /// opened again by a later `resumed`.
    started: bool,
    /// Native accessibility bridge. It is constructed while the window is
    /// still hidden, receives every winit event before the application, and
    /// publishes the retained AccessKit tree to AT-SPI/UIA/NSAccessibility.
    accessibility: Option<AccessKitAdapter>,
    event_loop_proxy: Option<EventLoopProxy<PlatformEvent>>,
    /// Remounts, resizes and title changes require a full tree update; ordinary
    /// semantic and geometry changes use the scene's proportional a11y-dirty update.
    accessibility_full_update_pending: bool,
    /// What the platform last saw, to detect structural, focus and modal changes.
    accessibility_published: host::AccessibilityPublished,
    /// last known cursor position in **physical** pixels.
    cursor: PhysicalPosition<f64>,
    /// Whether the cursor is inside the window. `cursor` keeps its last
    /// position after the pointer leaves, and a rebuild must not hover
    /// whatever sits there.
    cursor_inside: bool,
    /// Files winit reported since the last idle pass.
    file_drops: FileDropBatch,
    /// Last cursor sent to the window, avoiding redundant platform calls.
    cursor_icon: UiCursorIcon,
    /// Scene render key and paint epoch (scroll offsets and paint marks) the
    /// native cursor was last reconciled against; a frame that leaves both unchanged cannot have moved anything under a still pointer.
    cursor_synced_key: Option<(schnellui::scene::SceneRenderKey, u64)>,
    /// Logical area last handed to the input method, `None` while it is off.
    /// Focus on a text field turns it on; focus anywhere else turns it off.
    ime_area: Option<schnellui::scene::Rect>,
    /// Purpose last handed to the input method: a password field asks it not
    /// to learn or suggest what is typed.
    ime_purpose: crate::ImePurpose,
    /// Identity of the glyph atlas the renderer last saw. A remount or theme
    /// rebuild that carried the atlas over keeps it, so no texture reset is needed.
    glyph_atlas_id: u64,
    /// Structured JSONL recorder; absent is a zero-work steady state.
    interaction_trace: Option<InteractionRecorder>,
    /// Stable event category whose callback caused the latest remount poll.
    remount_trigger: &'static str,
    /// Monotonic count of accepted structural remounts.
    remount_count: u64,
    /// Monotonic count of accepted retained subtree replacements.
    subtree_replacement_count: u64,
    /// Monotonic remount counts grouped by the host-provided stable reason.
    remount_counts_by_reason: BTreeMap<String, u64>,
    /// Reason and triggering event for the latest accepted remount.
    last_remount: Option<(String, &'static str)>,
    /// initial window size in physical pixels (logical × scale).
    init_phys: PhysicalSize<u32>,
    /// The window system's scale factor for the window's monitor, as last
    /// reported; 0 until the window exists, when the app's own scale stands
    /// in for it. A change rescales the app by the same ratio.
    window_scale: f64,
    /// How far the window's scale factor has moved since the app was
    /// mounted (the current factor over the first). A replacement tree, built
    /// at the scale its hook knows, is rescaled by it.
    dpi_ratio: f64,
    /// optional auto-exit deadline (SOUL §8 smoke-test hook).
    deadline: Option<Instant>,
    /// Next paced redraw deadline, reset when the mounted app disables it.
    interval_deadline: Option<Instant>,
    /// Shared frame deadline for continuous/animated widget redraw sources.
    animation_deadline: Option<Instant>,
    /// live keyboard modifier state (shift/ctrl/…, SOUL §6.3 keyboard path).
    modifiers: ModifiersState,
    /// Physical Ctrl state backs up `ModifiersChanged`, which can lag a key
    /// event on some Wayland compositors. Terminal control chords must never
    /// degrade into printable characters.
    control_pressed: bool,
    /// Physical Shift state, for the same reason: without it Ctrl+Shift+C
    /// and Ctrl+Shift+V reach a terminal as Ctrl+C and Ctrl+V.
    shift_pressed: bool,
    /// Buttons whose press was consumed by a raw focused surface. Their
    /// move/release stream remains captured even outside its bounds.
    raw_pointer_capture: Vec<RawPointerButton>,
    /// the text input a left-button drag started on — `CursorMoved` extends its
    /// selection until the button releases (SOUL §6.3 pointer-selection path).
    drag_text: Option<SceneWidgetId>,
    /// Last editable press used to recognize native-style double/triple clicks.
    last_text_click: Option<TextClick>,
    /// The slider captured by a left-button press. Pointer movement scrubs its
    /// value even after the cursor leaves the original hit box.
    drag_slider: Option<SceneWidgetId>,
    /// The modal dialog layer a left press landed on. Its backdrop dismisses on
    /// the release, and only when that release is on the same backdrop, the
    /// way a browser click needs the press and the release on one target.
    backdrop_press: Option<SceneWidgetId>,
    /// The fingers on the window and what they are doing.
    touch: touch::TouchState,
    /// Tracks the ordinary left-button stream for opt-in pointer-edge scrolling.
    left_pointer_down: bool,
    /// The host's structural update hook. Ordinary input polls it immediately;
    /// scroll input defers it to the native redraw so a wheel burst coalesces.
    remount: Option<Box<dyn FnMut(schnellui::scene::Size) -> Option<WindowUpdate>>>,
    /// Which window this is, and the secondary windows the primary one hosts.
    multi: multi::MultiWindow,
}

mod event_handler;
mod frame;
mod multi;
// Also built for the crate's own tests, which drive the real pointer and key paths.
#[cfg(any(test, feature = "fuzzing"))]
#[cfg_attr(not(feature = "fuzzing"), allow(dead_code))]
pub(crate) mod headless;
mod host;
mod touch;
mod window_renderer;
pub(crate) use host::{run, run_headless};
#[cfg(test)]
mod tests;
