//! # multi_window: a second native window on the same state
//!
//! The primary window lists three items. Picking one sets a signal. The
//! "Inspector" button opens a second window whose label reads that same
//! signal, so picking another item in the first window changes the second one.
//! Closing the inspector, with its title bar or with its own Close button,
//! runs `App::on_window_closed` on the first window's app, which updates the
//! status line.
//!
//! Headless runs have no host to open windows. The scenarios queue the open
//! on the controller and drive the closed handler with
//! `App::dispatch_window_closed`, as the host would. Run
//! `multi_window --scenario list --windowed` for the real thing. That run also
//! keeps the primary window's size, position and maximized state in
//! `platform::app_state_dir()` with `App::persist_window_geometry`, so the
//! window opens where it was left.

use std::cell::Cell;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use clap::{Parser, ValueEnum};
use schnellui::a11y::{self, to_access_id, Role};
use schnellui::accesskit_action::{Action, ActionRequest};
use schnellui::accesskit_reexport::TreeId;
use schnellui::signal::{create_signal, Signal};
use schnellui::testing::{assert_value_contains, find_by_role_name};
use schnellui::view;
use schnellui::widgets::{Pad, Stack, View};
use schnellui::{App, WindowKey, WindowSpec};
use strum::IntoEnumIterator;

const APP_ID: &str = "dev.schnellui.MultiWindow";
const WINDOW_PADDING: f32 = 20.0;
const ITEMS: [&str; 3] = ["Alpha", "Beta", "Gamma"];
const INSPECTOR_SIZE: (u32, u32) = (300, 160);

fn stage(content: impl View) -> impl View {
    Stack::new()
        .fill()
        .child(Pad::all(WINDOW_PADDING).child(content))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, strum::EnumIter)]
#[clap(rename_all = "snake_case")]
enum Scenario {
    /// nothing picked, no inspector.
    List,
    /// "Beta" picked.
    Selected,
    /// "Beta" picked and the inspector asked for.
    InspectorOpen,
    /// the inspector asked for, then closed again.
    InspectorClosed,
    /// the inspector window's own content, with "Beta" picked.
    Inspector,
}

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Scenario::List => "list",
            Scenario::Selected => "selected",
            Scenario::InspectorOpen => "inspector_open",
            Scenario::InspectorClosed => "inspector_closed",
            Scenario::Inspector => "inspector",
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "multi_window",
    about = "schnellui one-shot screenshotter (SOUL §7.1)"
)]
struct Cli {
    #[arg(long, value_enum)]
    scenario: Option<Scenario>,
    #[arg(long)]
    out: Option<String>,
    #[arg(long, default_value_t = 420)]
    width: u32,
    #[arg(long, default_value_t = 260)]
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
    /// open a real window; the inspector then opens as a second one.
    #[arg(long)]
    windowed: bool,
    /// run the live event loop offscreen without opening a desktop window.
    #[arg(long, conflicts_with = "windowed")]
    headless_windowed: bool,
}

/// What the picked item reads as, shared by both windows.
fn selection_label(selected: Signal<usize>) -> String {
    match selected.get() {
        0 => "Nothing selected".to_string(),
        n => format!("Selected: {}", ITEMS[n - 1]),
    }
}

/// The inspector window: a title, the shared selection and a close button.
fn inspector_app(
    selected: Signal<usize>,
    close: impl FnMut() + 'static,
    width: u32,
    height: u32,
    scale: f32,
) -> App {
    let view = view! {
        column(gap = 8.0) {
            text { "Inspector" }
            text { (selection_label(selected)) }
            button(on:click = close) { "Close" }
        }
    };
    let mut app = App::mount_with_size_scaled(stage(view), width, height, scale);
    app.set_escape_exits(true);
    app
}

fn scenario_app(scenario: Scenario, width: u32, height: u32, scale: f32) -> App {
    let selected = create_signal(0usize);
    let status = create_signal("Inspector closed".to_string());
    if scenario == Scenario::Inspector {
        selected.set(2);
        return inspector_app(selected, || {}, width, height, scale);
    }
    // The controller exists before the view, so its buttons can hold it. The
    // app is made below and shares the same one.
    let app_windows = Rc::new(Cell::new(None::<schnellui::WindowsController>));
    let inspector = Rc::new(Cell::new(None::<WindowKey>));
    let open_inspector = {
        let app_windows = app_windows.clone();
        let inspector = inspector.clone();
        move || {
            let Some(windows) = app_windows.take() else {
                return;
            };
            app_windows.set(Some(windows.clone()));
            if inspector.get().is_some_and(|key| windows.is_open(key)) {
                return;
            }
            let spec = WindowSpec::new(
                "Inspector",
                INSPECTOR_SIZE.0 as f32,
                INSPECTOR_SIZE.1 as f32,
            )
            .min_size(200.0, 120.0);
            let closer = windows.clone();
            // The window's own Close button needs its key, which exists only after open.
            let key = Arc::new(AtomicU64::new(WindowKey::PRIMARY.id()));
            let key_for_close = key.clone();
            let opened = windows.open(spec, move || {
                inspector_app(
                    selected,
                    move || {
                        let key = WindowKey::from_id(key_for_close.load(Ordering::Relaxed));
                        if !key.is_primary() {
                            closer.close(key);
                        }
                    },
                    INSPECTOR_SIZE.0,
                    INSPECTOR_SIZE.1,
                    1.0,
                )
            });
            key.store(opened.id(), Ordering::Relaxed);
            inspector.set(Some(opened));
            status.set("Inspector open".to_string());
        }
    };
    let view = view! {
        column(gap = 8.0) {
            text { "Items" }
            row(gap = 8.0) {
                button(on:click = move || selected.set(1)) { "Alpha" }
                button(on:click = move || selected.set(2)) { "Beta" }
                button(on:click = move || selected.set(3)) { "Gamma" }
            }
            text { (selection_label(selected)) }
            button(on:click = open_inspector) { "Inspector" }
            text(role = Role::Status) { (status.get()) }
        }
    };
    let mut app = App::mount_with_size_scaled(stage(view), width, height, scale);
    app_windows.set(Some(app.windows()));
    app.set_escape_exits(true);
    app.on_window_closed(move |_| status.set("Inspector closed".to_string()));
    match scenario {
        Scenario::List | Scenario::Inspector => {}
        Scenario::Selected => click(&mut app, "Beta"),
        Scenario::InspectorOpen | Scenario::InspectorClosed => {
            click(&mut app, "Beta");
            click(&mut app, "Inspector");
            if scenario == Scenario::InspectorClosed {
                let opened = app.windows().keys().into_iter().last().expect("a key");
                app.dispatch_window_closed(opened);
            }
        }
    }
    app
}

/// Clicks the button named `name` through AccessKit, as a click would.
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

fn has_label(app: &App, text: &str) -> bool {
    app.find_widget(Role::Label, Some(text)).is_some()
}

fn run_assertions(scenario: Scenario, app: &mut App) -> Result<(), String> {
    let tree = a11y::dump_tree(app.scene());
    let need = |app: &App, text: &str| {
        has_label(app, text)
            .then_some(())
            .ok_or_else(|| format!("missing text {text:?}"))
    };
    match scenario {
        Scenario::Inspector => {
            need(app, "Inspector")?;
            need(app, "Selected: Beta")?;
            find_by_role_name(&tree, "button", Some("Close")).ok_or("missing Close button")?;
            return Ok(());
        }
        Scenario::List => {
            need(app, "Nothing selected")?;
            assert_value_contains(&tree, "status", None, "Inspector closed")?;
        }
        Scenario::Selected => {
            need(app, "Selected: Beta")?;
            assert_value_contains(&tree, "status", None, "Inspector closed")?;
        }
        Scenario::InspectorOpen => {
            need(app, "Selected: Beta")?;
            assert_value_contains(&tree, "status", None, "Inspector open")?;
            if app.windows().keys().len() != 2 {
                return Err("the inspector was not asked for".into());
            }
        }
        Scenario::InspectorClosed => {
            assert_value_contains(&tree, "status", None, "Inspector closed")?;
        }
    }
    for item in ITEMS {
        find_by_role_name(&tree, "button", Some(item)).ok_or_else(|| format!("missing {item}"))?;
    }
    find_by_role_name(&tree, "button", Some("Inspector")).ok_or("missing Inspector button")?;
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

fn main() -> ExitCode {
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
    let Some(scenario) = cli.scenario else {
        eprintln!("one of --scenario, --list, or --all is required");
        return ExitCode::FAILURE;
    };
    if cli.windowed || cli.headless_windowed {
        if let Err(e) = schnellui::platform::set_app_id(APP_ID) {
            eprintln!("app id: {e}");
        }
        let mut app = scenario_app(scenario, cli.width, cli.height, cli.scale);
        if cli.windowed {
            if let Some(dir) = schnellui::platform::app_state_dir() {
                app.persist_window_geometry(dir.join("window.json"));
            }
        }
        return match app.run_windowed("multi window") {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("windowed run failed: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let out = cli
        .out
        .clone()
        .unwrap_or_else(|| format!("{}.png", scenario.name()));
    render_one(scenario, &cli, &out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_resize_matches_a_fresh_mount() {
        schnellui::testing::fuzz::assert_resize_matches_fresh(
            Scenario::iter(),
            (420, 260),
            (360, 300),
            &[1.0, 1.5],
            scenario_app,
        );
    }

    #[test]
    fn scenarios_satisfy_their_assertions() {
        for scenario in Scenario::iter() {
            let mut app = scenario_app(scenario, 420, 260, 1.0);
            app.frame();
            run_assertions(scenario, &mut app)
                .unwrap_or_else(|e| panic!("{}: {e}", scenario.name()));
        }
    }

    #[test]
    fn the_second_window_follows_the_first_window_selection() {
        let selected = create_signal(0usize);
        let mut app = inspector_app(selected, || {}, 300, 160, 1.0);
        app.frame();
        assert!(has_label(&app, "Nothing selected"));
        selected.set(3);
        app.frame();
        assert!(has_label(&app, "Selected: Gamma"));
    }
}
