//! # windows_native: schnellui's Windows integration on one page (SOUL §7.1)
//!
//! One small window that uses every native seam schnellui has on Windows:
//!
//! - **Notification area icon** (`App::tray`): a menu with Show window, New
//!   note, a checked Notifications entry and Quit. Closing the window hides
//!   it to the tray (`App::set_close_to_tray`); `--start-hidden` starts there.
//! - **Jump list** (`App::jump_list`): right-click the taskbar button for New
//!   note, Pause notifications and Resume notifications. Each task starts the
//!   program again with `--task <id>`.
//! - **Single instance** (`platform::claim_instance`, `App::serve_instance`):
//!   that second start finds the running copy, hands it its arguments over a
//!   named pipe and ends, so the task runs in the window already open.
//! - **Global hotkey** (`App::register_global_shortcut`, `RegisterHotKey`):
//!   Ctrl+Alt+W brings the window back from anywhere, also from the tray.
//! - **Preferences** (`PlatformPreferences::detect`, `watch_preferences`):
//!   app theme, high contrast, animations and locale, updated live when they
//!   change in Settings.
//! - **Folder dialog** (`platform::pick_folder`, the shell's `IFileOpenDialog`)
//!   and the **clipboard** (`platform::SystemClipboard`).
//! - **Console** (`platform::attach_parent_console`): a release build is a GUI
//!   program, yet prints to the terminal that started it.
//! - **Window geometry** (`App::persist_window_geometry`): the window opens
//!   where it was left.
//!
//! Headless runs never touch the system, so the scenarios drive the same
//! handlers the system would call: `App::dispatch_tray_event`,
//! `App::dispatch_global_shortcut`, and the instance handler with a second
//! start's arguments. `--windowed` (or a jump list task) runs the real thing.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, OnceLock};

use clap::{Parser, ValueEnum};
use schnellui::a11y::{self, to_access_id, Role};
use schnellui::accesskit_action::{Action, ActionRequest};
use schnellui::accesskit_reexport::TreeId;
use schnellui::platform::{
    attach_parent_console, claim_instance, pick_folder, set_app_id, watch_preferences, ColorScheme,
    Contrast, GlobalShortcut, GlobalShortcutBinding, GlobalShortcutPhase, InstanceClaim,
    JumpCategory, JumpList, JumpListEvent, JumpTask, Locale, PlatformPreferences, PreferenceChange,
    SystemClipboard, TrayAction, TrayEvent, TrayIcon, TrayImage, TrayItem,
};
use schnellui::signal::{create_signal, Signal};
use schnellui::testing::{assert_value_contains, find_by_role_name};
use schnellui::view;
use schnellui::widgets::{Pad, Stack};
use schnellui::{App, RedrawSignal, Shortcut, TrayController, WindowRequest};
use strum::IntoEnumIterator;

/// The app id: the taskbar groups by it, the jump list belongs to it, and it
/// names the single instance pipe and the state directory.
const APP_ID: &str = "dev.schnellui.WindowsNative";
const TITLE: &str = "Windows integration";
const WINDOW_PADDING: f32 = 20.0;
/// What a jump list task's shortcut passes before the task id.
const TASK_FLAG: &str = "--task";
/// The global hotkey's id.
const SUMMON: &str = "summon";
/// The chord asked for; Windows either grants it or another app holds it.
const SUMMON_CHORD: &str = "Ctrl+Alt+W";

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, strum::EnumIter)]
#[clap(rename_all = "snake_case")]
enum Scenario {
    /// nothing happened yet.
    Overview,
    /// Notifications switched off from the tray menu.
    TrayMenu,
    /// two later starts from the jump list: New note, then Pause notifications.
    JumpTask,
    /// the global hotkey pressed twice.
    Hotkey,
    /// a folder chosen in the shell's folder dialog.
    Folder,
    /// the system set to high contrast and no animations.
    HighContrast,
}

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Scenario::Overview => "overview",
            Scenario::TrayMenu => "tray_menu",
            Scenario::JumpTask => "jump_task",
            Scenario::Hotkey => "hotkey",
            Scenario::Folder => "folder",
            Scenario::HighContrast => "high_contrast",
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "windows_native",
    about = "schnellui's Windows integration; one-shot screenshotter (SOUL §7.1)"
)]
struct Cli {
    #[arg(long, value_enum)]
    scenario: Option<Scenario>,
    #[arg(long)]
    out: Option<String>,
    #[arg(long, default_value_t = 560)]
    width: u32,
    #[arg(long, default_value_t = 320)]
    height: u32,
    #[arg(long, default_value_t = 1.0)]
    scale: f32,
    /// print scenario names one per line and exit.
    #[arg(long)]
    list: bool,
    /// render every scenario into `--out-dir`.
    #[arg(long)]
    all: bool,
    #[arg(long)]
    out_dir: Option<String>,
    /// write the semantic tree as JSON.
    #[arg(long)]
    dump_a11y: Option<String>,
    /// run the scenario's embedded a11y assertions, nonzero on failure.
    #[arg(long)]
    assert: bool,
    /// open a real window with the tray icon, jump list and hotkey.
    #[arg(long)]
    windowed: bool,
    /// run the live event loop offscreen without opening a desktop window.
    #[arg(long, conflicts_with = "windowed")]
    headless_windowed: bool,
    /// start in the tray, without a window.
    #[arg(long)]
    start_hidden: bool,
    /// run a jump list task: hand it to the running copy, or start live with
    /// it. The jump list's shortcuts pass this.
    #[arg(long)]
    task: Option<String>,
}

/// The app's state, one signal per line of the page.
#[derive(Clone, Copy)]
struct State {
    /// The last thing the system told the app.
    status: Signal<String>,
    notifications: Signal<bool>,
    notes: Signal<u32>,
    hotkeys: Signal<u32>,
    /// The chord Windows granted the hotkey, as the page shows it.
    hotkey_binding: Signal<String>,
    preferences: Signal<String>,
    folder: Signal<String>,
    console: Signal<String>,
}

impl State {
    fn new(preferences: &PlatformPreferences, console: String) -> Self {
        Self {
            status: create_signal("Ready. Try the tray icon or the taskbar button's menu.".into()),
            notifications: create_signal(true),
            notes: create_signal(0),
            hotkeys: create_signal(0),
            hotkey_binding: create_signal(format!("{SUMMON_CHORD} asked for")),
            preferences: create_signal(describe_preferences(preferences)),
            folder: create_signal("Folder: none chosen".into()),
            console: create_signal(console),
        }
    }

    /// Every line, for the clipboard.
    fn summary(self) -> String {
        [
            tray_line(self.notifications.get()),
            notes_line(self.notes.get()),
            hotkey_line(self.hotkeys.get(), &self.hotkey_binding.get()),
            self.preferences.get(),
            self.folder.get(),
            self.console.get(),
        ]
        .join("\n")
    }
}

fn tray_line(notifications: bool) -> String {
    if notifications {
        "Tray: notifications on".into()
    } else {
        "Tray: notifications paused".into()
    }
}

fn notes_line(notes: u32) -> String {
    match notes {
        1 => "Notes: 1 added".into(),
        n => format!("Notes: {n} added"),
    }
}

fn hotkey_line(presses: u32, binding: &str) -> String {
    let times = if presses == 1 { "time" } else { "times" };
    format!("Hotkey ({binding}): pressed {presses} {times}")
}

/// What the hotkey line says for the chords Windows reported.
fn describe_binding(bindings: &[GlobalShortcutBinding]) -> String {
    match bindings.iter().find(|b| b.id == SUMMON) {
        Some(b) if !b.trigger.is_empty() => b.trigger.clone(),
        Some(_) => format!("{SUMMON_CHORD} is taken by another app"),
        None => format!("{SUMMON_CHORD} not registered"),
    }
}

/// The preferences line. Windows reports the locale, the UI font size,
/// animations and high contrast; the light or dark app theme reaches each
/// window instead, so it shows only where a platform reports it.
fn describe_preferences(p: &PlatformPreferences) -> String {
    let mut parts = Vec::new();
    match p.color_scheme {
        Some(ColorScheme::Dark) => parts.push("dark".to_string()),
        Some(ColorScheme::Light) => parts.push("light".to_string()),
        None => {}
    }
    parts.push(match p.contrast {
        Some(Contrast::High) => "high contrast".into(),
        None => "normal contrast".into(),
    });
    if let Some(reduced) = p.reduced_motion {
        parts.push(
            if reduced {
                "no animations"
            } else {
                "animations"
            }
            .into(),
        );
    }
    parts.push(
        p.locales
            .first()
            .map_or_else(|| "no locale".to_string(), Locale::to_string),
    );
    if let Some(size) = p.base_font_size {
        parts.push(format!("UI font {size:.0} pt"));
    }
    if let Some(scale) = p.text_scale {
        parts.push(format!("text {:.0}%", scale * 100.0));
    }
    format!("System: {}", parts.join(", "))
}

/// Folds one live change into the snapshot.
fn apply_preference(p: &mut PlatformPreferences, change: PreferenceChange) {
    match change {
        PreferenceChange::ColorScheme(scheme) => p.color_scheme = scheme,
        PreferenceChange::Contrast(contrast) => p.contrast = contrast,
        PreferenceChange::ReducedMotion(reduced) => p.reduced_motion = Some(reduced),
        PreferenceChange::ReducedTransparency(reduced) => p.reduced_transparency = Some(reduced),
    }
}

/// Fixed preferences for headless scenarios, so screenshots do not depend on
/// the machine that renders them.
fn sample_preferences(high_contrast: bool) -> PlatformPreferences {
    PlatformPreferences {
        locales: Locale::parse("en-US").into_iter().collect(),
        base_font_size: Some(9.0),
        contrast: high_contrast.then_some(Contrast::High),
        reduced_motion: Some(high_contrast),
        ..PlatformPreferences::default()
    }
}

fn console_line(attached: bool) -> String {
    if attached {
        "Console: borrowed from the terminal that started it".into()
    } else if cfg!(debug_assertions) {
        "Console: a debug build keeps its own".into()
    } else {
        "Console: none, started as a GUI program".into()
    }
}

fn folder_line(folder: Option<&Path>) -> String {
    match folder {
        Some(path) => format!("Folder: {}", path.display()),
        None => "Folder: none chosen".into(),
    }
}

/// The task id in a start's arguments: `--task ID` or `--task=ID`.
fn task_from_args(args: &[String]) -> Option<&str> {
    args.iter().enumerate().find_map(|(i, arg)| {
        if arg == TASK_FLAG {
            args.get(i + 1).map(String::as_str)
        } else {
            arg.strip_prefix(TASK_FLAG)?.strip_prefix('=')
        }
    })
}

/// A 32 × 32 disc with a light dot: blue while notifications are on, grey
/// while they are paused.
fn tray_image(notifications: bool) -> TrayImage {
    const SIDE: u32 = 32;
    let (r, g, b) = if notifications {
        (0x25, 0x63, 0xeb)
    } else {
        (0x6b, 0x72, 0x80)
    };
    let centre = (SIDE as f32 - 1.0) / 2.0;
    let mut rgba = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let d = ((x as f32 - centre).powi(2) + (y as f32 - centre).powi(2)).sqrt();
            let alpha = ((centre + 0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u8;
            let px = if d < 6.0 {
                [0xff, 0xff, 0xff, alpha]
            } else {
                [r, g, b, alpha]
            };
            rgba.extend_from_slice(&px);
        }
    }
    TrayImage::from_rgba(SIDE, SIDE, rgba).expect("a 32 × 32 RGBA picture")
}

fn tray_icon(notifications: bool) -> TrayIcon {
    let tooltip = if notifications {
        "schnellui Windows integration"
    } else {
        "schnellui Windows integration (notifications paused)"
    };
    TrayIcon::new(APP_ID, tray_image(notifications))
        .tooltip(tooltip)
        .item(TrayAction::new("show", "Show window"))
        .item(TrayAction::new("new-note", "New note"))
        .item(TrayAction::new("notifications", "Notifications").checked(notifications))
        .item(TrayItem::Separator)
        .item(TrayAction::new("quit", "Quit"))
}

/// The taskbar button's menu. Windows keeps it after the app quits, without
/// the running-only tasks; choosing a task starts `windows_native --task ID`.
fn jump_list() -> JumpList {
    JumpList::new()
        .launch_args([TASK_FLAG])
        .task(JumpTask::new("new-note", "New note").description("Add a note in the running app"))
        .category(
            JumpCategory::new("Running app")
                .task(JumpTask::new("pause", "Pause notifications").running_only())
                .task(JumpTask::new("resume", "Resume notifications").running_only()),
        )
}

/// What the system's callbacks act on. Built after the app mounts, since it
/// holds the app's tray controller and window handle.
#[derive(Clone)]
struct Native {
    state: State,
    tray: TrayController,
    window: RedrawSignal,
}

impl Native {
    fn set_notifications(&self, on: bool) {
        self.state.notifications.set(on);
        self.tray.set(tray_icon(on));
    }

    /// Runs a task from the jump list or the tray menu. `false` for an id
    /// the app does not know.
    fn run_task(&self, id: &str, from: &str) -> bool {
        let label = match id {
            "new-note" => {
                self.state.notes.set(self.state.notes.get() + 1);
                self.window.request_window(WindowRequest::Show);
                "New note"
            }
            "pause" => {
                self.set_notifications(false);
                "Pause notifications"
            }
            "resume" => {
                self.set_notifications(true);
                "Resume notifications"
            }
            _ => {
                self.state.status.set(format!("{from}: no task {id:?}"));
                return false;
            }
        };
        self.state.status.set(format!("{from}: {label}"));
        true
    }

    /// A later start of the program, from the jump list or a shortcut,
    /// handed its arguments to this one.
    fn second_start(&self, args: &[String]) {
        match task_from_args(args) {
            Some(id) => {
                self.run_task(id, "Jump list");
            }
            None => {
                self.window.request_window(WindowRequest::Show);
                self.state
                    .status
                    .set("Started again: showing this window instead".into());
            }
        }
    }

    fn tray_event(&self, event: TrayEvent) {
        let status = self.state.status;
        match event {
            TrayEvent::Activated => {
                self.window.request_window(WindowRequest::Show);
                status.set("Tray: icon clicked".into());
            }
            TrayEvent::Item(id) => match id.as_str() {
                "show" => {
                    self.window.request_window(WindowRequest::Show);
                    status.set("Tray: Show window".into());
                }
                "new-note" => {
                    self.run_task("new-note", "Tray");
                }
                "notifications" => {
                    let on = !self.state.notifications.get();
                    self.set_notifications(on);
                    status.set(tray_line(on));
                }
                "quit" => self.window.request_window(WindowRequest::Quit),
                other => status.set(format!("Tray: no entry {other:?}")),
            },
            TrayEvent::Failed(error) => status.set(format!("Tray: {error}")),
        }
    }

    fn hotkey(&self, phase: GlobalShortcutPhase) {
        if phase != GlobalShortcutPhase::Pressed {
            return;
        }
        self.state.hotkeys.set(self.state.hotkeys.get() + 1);
        self.window.request_window(WindowRequest::Show);
        self.window.request_focus();
        self.state.status.set(format!("Hotkey: {SUMMON_CHORD}"));
    }
}

/// What a folder dialog's answer does to the page. Runs on the dialog's
/// thread in a live run, so it wakes the window afterwards.
fn folder_chosen(state: State, folder: Option<PathBuf>) {
    match &folder {
        Some(_) => state.status.set("Folder dialog: folder chosen".into()),
        None => state.status.set("Folder dialog: cancelled".into()),
    }
    if folder.is_some() {
        state.folder.set(folder_line(folder.as_deref()));
    }
}

/// How the page is built.
struct Setup {
    /// Whether buttons may open the folder dialog and write the clipboard.
    /// Off for headless runs, which leave the system alone.
    native: bool,
    preferences: PlatformPreferences,
    console: String,
}

impl Setup {
    fn headless(scenario: Scenario) -> Self {
        Self {
            native: false,
            preferences: sample_preferences(scenario == Scenario::HighContrast),
            console: console_line(false),
        }
    }
}

fn scenario_app(scenario: Scenario, width: u32, height: u32, scale: f32) -> App {
    build(scenario, Setup::headless(scenario), width, height, scale).0
}

fn build(scenario: Scenario, setup: Setup, width: u32, height: u32, scale: f32) -> (App, Native) {
    let state = State::new(&setup.preferences, setup.console);
    let State {
        status,
        notifications,
        notes,
        hotkeys,
        hotkey_binding,
        preferences,
        folder,
        console,
    } = state;
    let native = setup.native;
    // The buttons exist before the app, and with it the window handle.
    let window = Arc::new(OnceLock::<RedrawSignal>::new());

    let choose_folder = {
        let window = window.clone();
        move || {
            if !native {
                status.set("Folder dialog: needs a --windowed run".into());
                return;
            }
            let window = window.clone();
            let shown = pick_folder("Choose a working folder", move |chosen| {
                folder_chosen(state, chosen);
                if let Some(window) = window.get() {
                    window.request_redraw();
                }
            });
            if !shown {
                status.set("Folder dialog: not available".into());
            }
        }
    };
    let copy_summary = move || {
        if !native {
            status.set("Clipboard: needs a --windowed run".into());
            return;
        }
        match SystemClipboard::new().write_text(state.summary()) {
            Ok(()) => status.set("Clipboard: page copied as text".into()),
            Err(error) => status.set(format!("Clipboard: {error}")),
        }
    };
    let hide = {
        let window = window.clone();
        move || {
            if let Some(window) = window.get() {
                window.request_window(WindowRequest::Hide);
            }
        }
    };
    let quit = {
        let window = window.clone();
        move || {
            if let Some(window) = window.get() {
                window.request_window(WindowRequest::Quit);
            }
        }
    };

    let view = view! {
        column(gap = 8.0) {
            text(size = 20.0) { "Windows integration" }
            text(role = Role::Status) { (status.get()) }
            text { (tray_line(notifications.get())) }
            text { (notes_line(notes.get())) }
            text { (hotkey_line(hotkeys.get(), &hotkey_binding.get())) }
            text { (preferences.get()) }
            text { (folder.get()) }
            text { (console.get()) }
            text { "Closing the window hides it to the tray; quit from there." }
            row(gap = 8.0) {
                button(on:click = choose_folder) { "Choose folder" }
                button(on:click = copy_summary) { "Copy summary" }
                button(on:click = hide) { "Hide to tray" }
                button(on:click = quit) { "Quit" }
            }
        }
    };
    let stage = Stack::new()
        .fill()
        .child(Pad::all(WINDOW_PADDING).child(view));
    let mut app = App::mount_with_size_scaled(stage, width, height, scale);
    let _ = window.set(app.redraw_signal());

    let ctx = Native {
        state,
        tray: app.tray(),
        window: app.redraw_signal(),
    };
    ctx.tray.set(tray_icon(true));
    app.on_tray_event({
        let ctx = ctx.clone();
        move |event| ctx.tray_event(event)
    });
    app.jump_list().set(jump_list());
    app.on_jump_list_event({
        let ctx = ctx.clone();
        move |event| match event {
            JumpListEvent::Task(id) => {
                ctx.run_task(&id, "Jump list");
            }
            JumpListEvent::Failed(error) => ctx.state.status.set(format!("Jump list: {error}")),
        }
    });
    app.register_global_shortcut(
        GlobalShortcut::new(SUMMON, "Show the Windows integration window")
            .preferred_trigger(Shortcut::new('w', true, false, true)),
        {
            let ctx = ctx.clone();
            move |phase| ctx.hotkey(phase)
        },
    );
    app.on_global_shortcuts_changed(move |bindings| {
        hotkey_binding.set(describe_binding(bindings));
    });

    match scenario {
        Scenario::Overview | Scenario::HighContrast => {}
        Scenario::TrayMenu => {
            app.dispatch_tray_event(TrayEvent::Item("notifications".into()));
        }
        Scenario::JumpTask => {
            for id in ["new-note", "pause"] {
                ctx.second_start(&[TASK_FLAG.into(), id.into()]);
            }
        }
        Scenario::Hotkey => {
            for _ in 0..2 {
                app.dispatch_global_shortcut(SUMMON, GlobalShortcutPhase::Pressed);
            }
        }
        Scenario::Folder => {
            // What the shell's dialog hands back; a click on the button opens it.
            click(&mut app, "Choose folder");
            folder_chosen(state, Some(PathBuf::from(r"C:\Users\Public\Documents")));
        }
    }
    (app, ctx)
}

fn click(app: &mut App, name: &str) {
    let Some(id) = app.find_widget(Role::Button, Some(name)) else {
        eprintln!("drive: no button named {name:?}");
        return;
    };
    app.dispatch_action(&ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: to_access_id(id),
        data: None,
    });
}

fn run_assertions(scenario: Scenario, app: &mut App) -> Result<(), String> {
    let tree = a11y::dump_tree(app.scene());
    find_by_role_name(&tree, "status", None).ok_or("missing status text")?;
    let need = |app: &App, text: &str| {
        app.find_widget(Role::Label, Some(text))
            .map(|_| ())
            .ok_or_else(|| format!("no label {text:?}"))
    };
    for button in ["Choose folder", "Copy summary", "Hide to tray", "Quit"] {
        app.find_widget(Role::Button, Some(button))
            .ok_or_else(|| format!("no button {button:?}"))?;
    }

    let notifications = scenario != Scenario::TrayMenu && scenario != Scenario::JumpTask;
    let icon = app.tray().icon().ok_or("no tray icon set")?;
    let checked = icon
        .find_action("notifications")
        .and_then(|action| action.checked_state());
    if checked != Some(notifications) {
        return Err(format!("tray Notifications entry checked: {checked:?}"));
    }
    if app.jump_list().list() != Some(jump_list()) {
        return Err("the jump list is not set".into());
    }
    let ids: Vec<_> = app.registered_global_shortcuts().map(|s| s.id()).collect();
    if ids != [SUMMON] {
        return Err(format!("registered hotkeys {ids:?}"));
    }
    if !app.global_shortcuts().is_empty() {
        return Err("a headless run must not get bindings from the system".into());
    }
    need(app, &tray_line(notifications))?;

    match scenario {
        Scenario::Overview => {
            assert_value_contains(&tree, "status", None, "Ready")?;
            need(app, "Notes: 0 added")?;
            need(app, "Folder: none chosen")?;
            need(
                app,
                "System: normal contrast, animations, en-US, UI font 9 pt",
            )?;
        }
        Scenario::TrayMenu => {
            assert_value_contains(&tree, "status", None, "Tray: notifications paused")?;
        }
        Scenario::JumpTask => {
            assert_value_contains(&tree, "status", None, "Jump list: Pause notifications")?;
            need(app, "Notes: 1 added")?;
        }
        Scenario::Hotkey => {
            assert_value_contains(&tree, "status", None, "Hotkey: Ctrl+Alt+W")?;
            need(app, "Hotkey (Ctrl+Alt+W asked for): pressed 2 times")?;
        }
        Scenario::Folder => {
            assert_value_contains(&tree, "status", None, "folder chosen")?;
            need(app, r"Folder: C:\Users\Public\Documents")?;
        }
        Scenario::HighContrast => {
            need(
                app,
                "System: high contrast, no animations, en-US, UI font 9 pt",
            )?;
        }
    }
    Ok(())
}

fn render_one(scenario: Scenario, cli: &Cli, out: &str) -> ExitCode {
    let mut app = scenario_app(scenario, cli.width, cli.height, cli.scale);
    app.frame();
    if let Some(path) = &cli.dump_a11y {
        if let Err(e) = app.dump_a11y(path) {
            eprintln!("dump-a11y failed: {e}");
            return ExitCode::FAILURE;
        }
    }
    if cli.assert {
        if let Err(e) = run_assertions(scenario, &mut app) {
            eprintln!("assertion failed: {e}");
            return ExitCode::FAILURE;
        }
    }
    if let Err(e) = app.render_to_png(out) {
        eprintln!("render failed: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// The live app: one copy per user, a real window, tray icon, jump list,
/// hotkey and preference watcher.
fn run_live(cli: &Cli, console_attached: bool) -> ExitCode {
    // The taskbar groups windows, and the jump list and state directory are
    // kept, by app id. Set it before the first window.
    if let Err(e) = set_app_id(APP_ID) {
        eprintln!("app id: {e}");
    }
    let native = !cli.headless_windowed;
    let server = if native {
        match claim_instance(APP_ID) {
            Ok(InstanceClaim::Primary(server)) => Some(server),
            Ok(InstanceClaim::Secondary(client)) => {
                // Another copy runs: hand it this start's arguments, such as
                // a jump list task, and end. It brings its window forward.
                let args: Vec<String> = std::env::args().skip(1).collect();
                return match client.send(&args) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("could not reach the running copy: {e}");
                        ExitCode::FAILURE
                    }
                };
            }
            Err(e) => {
                eprintln!("single instance: {e}; running on its own");
                None
            }
        }
    } else {
        None
    };

    let preferences = if native {
        PlatformPreferences::detect()
    } else {
        sample_preferences(false)
    };
    let setup = Setup {
        native,
        preferences: preferences.clone(),
        console: console_line(console_attached),
    };
    let scenario = cli.scenario.unwrap_or(Scenario::Overview);
    let (mut app, ctx) = build(scenario, setup, cli.width, cli.height, cli.scale);

    if native {
        if let Some(dir) = schnellui::platform::app_state_dir() {
            app.persist_window_geometry(dir.join("window.json"));
        }
        app.set_close_to_tray(true);
        app.set_start_hidden(cli.start_hidden);
        if let Some(server) = server {
            let ctx = ctx.clone();
            app.serve_instance(server, move |args| ctx.second_start(&args));
        }
        // Windows reports high contrast and animations as they change; the
        // snapshot keeps the rest of what `detect` read.
        let snapshot = Arc::new(Mutex::new(preferences));
        let (line, window) = (ctx.state.preferences, ctx.window.clone());
        watch_preferences(move |change| {
            if let Ok(mut current) = snapshot.lock() {
                apply_preference(&mut current, change);
                line.set(describe_preferences(&current));
            }
            window.request_redraw();
            true
        });
    }
    if let Some(task) = &cli.task {
        ctx.run_task(task, "Started with");
    }

    match app.run_windowed(TITLE) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("windowed run failed: {e}");
            ExitCode::FAILURE
        }
    }
}

pub fn main() -> ExitCode {
    // First, before anything prints: a release build has no console of its
    // own, so borrow the terminal's.
    let console_attached = attach_parent_console();
    let cli = Cli::parse();
    if cli.headless_windowed {
        std::env::set_var("SCHNELLUI_HEADLESS_WINDOWED", "1");
    }
    if cli.list {
        for s in Scenario::iter() {
            println!("{}", s.name());
        }
        return ExitCode::SUCCESS;
    }
    if cli.all {
        let dir = cli.out_dir.clone().unwrap_or_else(|| ".".to_string());
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("could not create out-dir {dir:?}: {e}");
            return ExitCode::FAILURE;
        }
        for s in Scenario::iter() {
            let code = render_one(s, &cli, &format!("{dir}/{}.png", s.name()));
            if code != ExitCode::SUCCESS {
                return code;
            }
        }
        return ExitCode::SUCCESS;
    }
    // A jump list task starts the program with only `--task ID`: that is a
    // live start too.
    if cli.windowed || cli.headless_windowed || cli.task.is_some() {
        return run_live(&cli, console_attached);
    }
    let Some(scenario) = cli.scenario else {
        eprintln!("one of --scenario, --list, --all, --windowed or --task is required");
        return ExitCode::FAILURE;
    };
    let out = cli
        .out
        .clone()
        .unwrap_or_else(|| format!("{}.png", scenario.name()));
    render_one(scenario, &cli, &out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resize the live window: every scenario lays out as a fresh mount at the
    /// new size does, so no size from the launch is left in the page.
    #[test]
    fn a_live_resize_matches_a_fresh_mount() {
        schnellui::testing::fuzz::assert_resize_matches_fresh(
            Scenario::iter(),
            (560, 320),
            (480, 440),
            &[1.0, 1.5],
            scenario_app,
        );
    }

    #[test]
    fn scenarios_satisfy_their_assertions() {
        for scenario in Scenario::iter() {
            let mut app = scenario_app(scenario, 560, 320, 1.0);
            app.frame();
            run_assertions(scenario, &mut app)
                .unwrap_or_else(|e| panic!("{}: {e}", scenario.name()));
        }
    }

    #[test]
    fn a_jump_list_task_reads_from_the_arguments() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(task_from_args(&args(&["--task", "pause"])), Some("pause"));
        assert_eq!(
            task_from_args(&args(&["--windowed", "--task=resume"])),
            Some("resume")
        );
        assert_eq!(task_from_args(&args(&["--task"])), None);
        assert_eq!(task_from_args(&args(&["--windowed"])), None);
        assert_eq!(task_from_args(&args(&["--tasks=x"])), None);
    }

    #[test]
    fn every_jump_list_task_is_one_the_app_runs() {
        let mut app = scenario_app(Scenario::Overview, 560, 320, 1.0);
        let ctx = Native {
            state: State::new(&sample_preferences(false), String::new()),
            tray: app.tray(),
            window: app.redraw_signal(),
        };
        let list = jump_list();
        let ids = list
            .tasks()
            .iter()
            .chain(list.categories().iter().flat_map(|c| c.tasks()))
            .map(JumpTask::id);
        for id in ids {
            assert!(ctx.run_task(id, "Jump list"), "{id}");
        }
        assert!(!ctx.run_task("missing", "Jump list"));
    }

    #[test]
    fn the_hotkey_line_shows_what_windows_granted() {
        let binding = |trigger: &str| GlobalShortcutBinding {
            id: SUMMON.into(),
            description: String::new(),
            trigger: trigger.into(),
        };
        assert_eq!(describe_binding(&[binding("Ctrl+Alt+W")]), "Ctrl+Alt+W");
        assert_eq!(
            describe_binding(&[binding("")]),
            "Ctrl+Alt+W is taken by another app"
        );
        assert_eq!(describe_binding(&[]), "Ctrl+Alt+W not registered");
    }

    #[test]
    fn live_changes_fold_into_the_snapshot() {
        let mut p = sample_preferences(false);
        apply_preference(&mut p, PreferenceChange::Contrast(Some(Contrast::High)));
        apply_preference(&mut p, PreferenceChange::ReducedMotion(true));
        assert_eq!(
            describe_preferences(&p),
            "System: high contrast, no animations, en-US, UI font 9 pt"
        );
    }

    #[test]
    fn the_tray_picture_is_opaque_in_the_middle_and_clear_in_the_corner() {
        let image = tray_image(true);
        let alpha = |x: usize, y: usize| image.rgba()[(y * 32 + x) * 4 + 3];
        assert_eq!(alpha(16, 16), 255);
        assert_eq!(alpha(0, 0), 0);
    }
}
