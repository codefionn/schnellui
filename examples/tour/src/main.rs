//! # tour — spotlights, callouts and explainer dialogs on one small app screen
//!
//! A notes app: a toolbar with Save and Share, a sidebar list in a scroll view, a
//! form, and a Help button in the footer. Each scenario puts one tour step on top
//! of it: a callout under a button, a callout that flips above a target at the
//! bottom edge, a bare ring, an explainer dialog on a form field, a centred
//! stepper dialog that stays lit while the page is dimmed, a dark theme with
//! custom tokens, a target that is not on screen, and a target inside the scroll
//! view that is revealed when the step shows.
//!
//! In `--windowed` mode the scenarios are the steps of a real tour: Next, Back and Skip
//! move between them (each step remounts the app, as dialogs do) and Escape ends
//! the tour.
//!
//! Run:
//! `cargo run -p tour -- --scenario callout_below --assert --out tour.png`
//! `cargo run -p tour -- --all --assert --out-dir shots/tour`
//! `cargo run -p tour -- --scenario callout_below --windowed`

use std::process::ExitCode;

use clap::{Parser, ValueEnum};
use schnellui::a11y::{self, A11yNodeDump, A11yTreeDump, Role};
use schnellui::scene::{Color, ComponentRef, Point, Rect, Size, WidgetKind};
use schnellui::testing::find_by_role_name;
use schnellui::widgets::{
    Align, Button, ButtonAppearance, Checkbox, Column, Dialog, Divider, Flex, List, ListItem, Pad,
    Row, Scroll, Spacer, Spotlight, SpotlightPlacement, SpotlightStyle, Text, TextInput, Theme,
    View,
};
use schnellui::{App, State};
use strum::IntoEnumIterator;

/// How many notes the sidebar lists. Enough to scroll.
const NOTES: usize = 30;
/// The note the `scrolled_target` step points at: well below the first screen.
const FAR_NOTE: usize = 24;
/// The note the stepper step lights.
const NEAR_NOTE: usize = 2;
/// The step count the stepper dialog claims. The tour has more steps than that;
/// the dialog stands for a longer onboarding flow.
const STEPPER_TITLE: &str = "Step 2 of 4";

/// The dark theme with tokens set by hand: a deeper dim, a warm ring, a callout
/// a shade lighter than the page.
fn tuned_dark() -> Theme {
    Theme {
        spotlight: SpotlightStyle {
            scrim: Some(Color::rgba(0x04, 0x06, 0x0c, 0xa8)),
            ring: Some(Color::rgb(0xf2, 0xb1, 0x4a)),
            ring_width: Some(3.0),
            hole_padding: Some(8.0),
            callout_surface: Some(Color::rgb(0x3a, 0x3f, 0x4a)),
            callout_border: Some(Color::rgb(0xf2, 0xb1, 0x4a)),
            arrow_size: Some(9.0),
            ..SpotlightStyle::AUTO
        },
        ..schnellui::theme::DARK
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, strum::EnumIter)]
#[clap(rename_all = "snake_case")]
enum Scenario {
    /// A callout with Next and Skip under the Save button.
    CalloutBelow,
    /// The Help button sits on the bottom edge, so its callout flips above.
    CalloutFlipNearEdge,
    /// A ring around Share and no dim, callout or arrow.
    BareHighlight,
    /// A modal explainer dialog beside the Title field.
    ExplainerDialog,
    /// A centred stepper dialog stays undimmed while a spotlight lights a note.
    StepperExempt,
    /// The dark theme with custom spotlight tokens.
    ThemedDark,
    /// The target is not in the tree: no hole, a centred callout under a full dim.
    MissingTarget,
    /// The target is a note far down the sidebar, revealed when the step shows.
    ScrolledTarget,
}

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Scenario::CalloutBelow => "callout_below",
            Scenario::CalloutFlipNearEdge => "callout_flip_near_edge",
            Scenario::BareHighlight => "bare_highlight",
            Scenario::ExplainerDialog => "explainer_dialog",
            Scenario::StepperExempt => "stepper_exempt",
            Scenario::ThemedDark => "themed_dark",
            Scenario::MissingTarget => "missing_target",
            Scenario::ScrolledTarget => "scrolled_target",
        }
    }

    /// The name of the callout dialog, where the scenario has one.
    fn callout_name(self) -> Option<&'static str> {
        match self {
            Scenario::CalloutBelow => Some("Save your note"),
            Scenario::CalloutFlipNearEdge => Some("Need a hand?"),
            Scenario::BareHighlight => None,
            Scenario::ExplainerDialog => Some("Note title"),
            Scenario::StepperExempt => Some(STEPPER_TITLE),
            Scenario::ThemedDark => Some("Share with the team"),
            Scenario::MissingTarget => Some("Nothing to point at"),
            Scenario::ScrolledTarget => Some("Jump to any note"),
        }
    }

    fn message(self) -> &'static str {
        match self {
            Scenario::CalloutBelow => {
                "Save keeps a copy on this device and syncs it when you are online."
            }
            Scenario::CalloutFlipNearEdge => "Help opens the guide for the screen you are on.",
            Scenario::BareHighlight => "",
            Scenario::ExplainerDialog => "The title is the first line readers see in the sidebar.",
            Scenario::StepperExempt => "This dialog stays usable while the page is dimmed.",
            Scenario::ThemedDark => "Share sends a read-only link to everyone on your team.",
            Scenario::MissingTarget => "The element this step explains is not on screen.",
            Scenario::ScrolledTarget => {
                "Notes far down the list scroll into view when a step points at them."
            }
        }
    }

    fn index(self) -> usize {
        Scenario::iter().position(|s| s == self).unwrap_or(0)
    }
}

/// The live tour: which step shows, and whether the window must remount to show
/// a change. One-shot runs never read it.
#[derive(Clone)]
struct Tour(State<TourState>);

struct TourState {
    /// `None` once the tour is skipped or finished.
    step: Option<usize>,
    remount: bool,
}

impl Tour {
    fn at(scenario: Scenario) -> Tour {
        Tour(State::new(TourState {
            step: Some(scenario.index()),
            remount: false,
        }))
    }

    fn go(&self, step: Option<usize>) {
        self.0.update(|state| {
            state.step = step;
            state.remount = true;
        });
    }

    fn next(&self) {
        let steps = Scenario::iter().count();
        let step = self.0.read(|state| state.step);
        self.go(step.and_then(|s| (s + 1 < steps).then_some(s + 1)));
    }

    fn back(&self) {
        let step = self.0.read(|state| state.step);
        self.go(step.map(|s| s.saturating_sub(1)));
    }

    fn skip(&self) {
        self.go(None);
    }

    fn step(&self) -> Option<Scenario> {
        self.0
            .read(|state| state.step)
            .and_then(|s| Scenario::iter().nth(s))
    }

    fn take_remount(&self) -> bool {
        self.0.update(|state| std::mem::take(&mut state.remount))
    }
}

/// The refs the page tags and the steps point at.
#[derive(Clone, Copy)]
struct Refs {
    save: ComponentRef,
    share: ComponentRef,
    help: ComponentRef,
    title: ComponentRef,
    near_note: ComponentRef,
    far_note: ComponentRef,
    absent: ComponentRef,
}

impl Refs {
    fn new() -> Refs {
        Refs {
            save: ComponentRef::new(),
            share: ComponentRef::new(),
            help: ComponentRef::new(),
            title: ComponentRef::new(),
            near_note: ComponentRef::new(),
            far_note: ComponentRef::new(),
            absent: ComponentRef::new(),
        }
    }
}

/// The notes app screen under every step. It fills the window.
fn screen(refs: Refs, overlay: impl View) -> impl View {
    let toolbar = Pad::all(12.0).child(
        Row::new()
            .gap(8.0)
            .align(Align::Center)
            .child(Text::new("Linden Notes").size(20.0))
            .child(Spacer::new())
            .child(Button::new("Save").with_ref(refs.save))
            .child(
                Button::new("Share")
                    .appearance(ButtonAppearance::Outline)
                    .with_ref(refs.share),
            ),
    );
    let mut notes = List::new().gap(2.0);
    for i in 0..NOTES {
        let item = ListItem::new(format!("Note {}", i + 1)).selected(i == 0);
        notes = match i {
            NEAR_NOTE => notes.child(item.with_ref(refs.near_note)),
            FAR_NOTE => notes.child(item.with_ref(refs.far_note)),
            _ => notes.child(item),
        };
    }
    let sidebar =
        Pad::all(12.0).child(Scroll::new().label("Notes").size(240.0, 380.0).child(notes));
    let form = Pad::all(12.0).child(
        Column::new()
            .gap(12.0)
            .child(Text::new("Note details").size(18.0))
            .child(
                TextInput::new("Trip checklist")
                    .label("Title")
                    .with_ref(refs.title),
            )
            .child(TextInput::new("Ana Ruiz").label("Author"))
            .child(
                Row::new()
                    .gap(8.0)
                    .align(Align::Center)
                    .child(Checkbox::new(true).name("Sync across devices"))
                    .child(Text::new("Sync across devices")),
            ),
    );
    let footer = Pad::all(12.0).child(
        Row::new()
            .align(Align::Center)
            .child(Text::new("Draft saved 2 minutes ago").size(13.0))
            .child(Spacer::new())
            .child(
                Button::new("Help")
                    .appearance(ButtonAppearance::Outline)
                    .with_ref(refs.help),
            ),
    );
    Column::new()
        .fill()
        .align(Align::Stretch)
        .child(toolbar)
        .child(Divider::new())
        .child(
            Flex::new()
                .grow(1.0)
                .shrink(1.0)
                .child(Row::new().child(sidebar).child(form)),
        )
        .child(Divider::new())
        .child(footer)
        .child(overlay)
}

/// Skip, Back and Next for a step. The last step ends the tour with Done.
fn controls(tour: &Tour, scenario: Scenario) -> Row {
    let first = scenario.index() == 0;
    let last = scenario.index() + 1 == Scenario::iter().count();
    let (skip, back, next) = (tour.clone(), tour.clone(), tour.clone());
    let mut row = Row::new().gap(8.0).align(Align::Center).child(
        Button::new("Skip")
            .appearance(ButtonAppearance::Outline)
            .on_click(move || skip.skip()),
    );
    if !first {
        row = row.child(
            Button::new("Back")
                .appearance(ButtonAppearance::Outline)
                .on_click(move || back.back()),
        );
    }
    row.child(Button::new(if last { "Done" } else { "Next" }).on_click(move || next.next()))
}

/// A callout spotlight with the step's texts, controls and Escape handling.
fn callout(tour: &Tour, scenario: Scenario, target: ComponentRef) -> Spotlight {
    let skip = tour.clone();
    Spotlight::new(target)
        .title(scenario.callout_name().unwrap_or_default())
        .message(scenario.message())
        .child(controls(tour, scenario))
        .on_dismiss(move || skip.skip())
}

fn build(tour: &Tour, scenario: Scenario, refs: Refs) -> Box<dyn View> {
    let skip = tour.clone();
    match scenario {
        Scenario::CalloutBelow => Box::new(screen(refs, callout(tour, scenario, refs.save))),
        Scenario::CalloutFlipNearEdge => Box::new(screen(
            refs,
            callout(tour, scenario, refs.help).placement(SpotlightPlacement::Auto),
        )),
        Scenario::BareHighlight => Box::new(screen(
            refs,
            Spotlight::new(refs.share)
                .dim(false)
                .on_dismiss(move || skip.skip()),
        )),
        Scenario::ExplainerDialog => Box::new(screen(
            refs,
            Dialog::new("Note title")
                .explains(refs.title)
                .explain_ring(true)
                .on_dismiss(move || skip.skip())
                .child(Text::new(scenario.message()))
                .child(controls(tour, scenario)),
        )),
        Scenario::StepperExempt => {
            let (back, next) = (tour.clone(), tour.clone());
            Box::new(screen(
                refs,
                Column::new()
                    .child(
                        Spotlight::new(refs.near_note)
                            .ring(true)
                            .on_dismiss(move || skip.skip()),
                    )
                    .child(
                        Dialog::new(STEPPER_TITLE)
                            .modeless()
                            .above_spotlight()
                            .child(Text::new(scenario.message()))
                            .child(
                                Row::new()
                                    .gap(8.0)
                                    .child(
                                        Button::new("Back")
                                            .appearance(ButtonAppearance::Outline)
                                            .on_click(move || back.back()),
                                    )
                                    .child(Button::new("Next").on_click(move || next.next())),
                            ),
                    ),
            ))
        }
        Scenario::ThemedDark => Box::new(screen(refs, callout(tour, scenario, refs.share))),
        Scenario::MissingTarget => Box::new(screen(refs, callout(tour, scenario, refs.absent))),
        Scenario::ScrolledTarget => Box::new(screen(refs, callout(tour, scenario, refs.far_note))),
    }
}

fn mount(tour: &Tour, scenario: Scenario, width: u32, height: u32, scale: f32) -> (App, Refs) {
    let refs = Refs::new();
    let theme = if scenario == Scenario::ThemedDark {
        tuned_dark()
    } else {
        schnellui::theme::LIGHT
    };
    let mut app =
        App::mount_with_theme_size_scaled(theme, build(tour, scenario, refs), width, height, scale);
    app.set_clear_color(theme.page);
    app.frame();
    (app, refs)
}

fn scenario_app(tour: &Tour, scenario: Scenario, width: u32, height: u32, scale: f32) -> App {
    mount(tour, scenario, width, height, scale).0
}

/// What a windowed run shows now: the current step, or the bare screen once the
/// tour is over.
fn live_app(tour: &Tour, scenario: Scenario, width: u32, height: u32, scale: f32) -> App {
    match tour.step() {
        Some(step) => scenario_app(tour, step, width, height, scale),
        None => {
            let _ = scenario;
            let mut app = App::mount_with_theme_size_scaled(
                schnellui::theme::LIGHT,
                screen(Refs::new(), Spacer::new()),
                width,
                height,
                scale,
            );
            app.set_clear_color(schnellui::theme::LIGHT.page);
            app.frame();
            app
        }
    }
}

fn remount_hook(tour: Tour, scenario: Scenario, scale: f32) -> impl FnMut(Size) -> Option<App> {
    move |viewport| {
        tour.take_remount().then(|| {
            let (width, height) = (
                viewport.width.round().max(1.0) as u32,
                viewport.height.round().max(1.0) as u32,
            );
            live_app(&tour, scenario, width, height, scale)
        })
    }
}

// ---- assertions -----------------------------------------------------------

fn find_node<'a>(
    node: &'a A11yNodeDump,
    pred: &dyn Fn(&A11yNodeDump) -> bool,
) -> Option<&'a A11yNodeDump> {
    if pred(node) {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_node(child, pred))
}

fn tree_find<'a>(
    tree: &'a A11yTreeDump,
    pred: &dyn Fn(&A11yNodeDump) -> bool,
) -> Option<&'a A11yNodeDump> {
    tree.root.as_ref().and_then(|root| find_node(root, pred))
}

fn centre(rect: Rect) -> Point {
    Point {
        x: rect.x + rect.width / 2.0,
        y: rect.y + rect.height / 2.0,
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

fn contains_rect(outer: Rect, inner: Rect) -> bool {
    const EPS: f32 = 0.5;
    inner.x >= outer.x - EPS
        && inner.y >= outer.y - EPS
        && inner.right() <= outer.right() + EPS
        && inner.bottom() <= outer.bottom() + EPS
}

fn rect_of(app: &App, target: ComponentRef) -> Result<Rect, String> {
    let id = app.resolve_ref(target).ok_or("target did not resolve")?;
    Ok(app.scene().composited_rect(id))
}

fn button_rect(app: &App, name: &str) -> Result<Rect, String> {
    let id = app
        .find_widget(Role::Button, Some(name))
        .ok_or(format!("no button {name:?}"))?;
    Ok(app.scene().composited_rect(id))
}

/// How far the arrow tip may stand from the hole edge it points at.
const TIP_REACH: f32 = 16.0;

/// The side of the target a callout sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Below,
    Above,
    End,
    Start,
}

/// The hole holds the target, the callout is beside it and not over it, and the
/// arrow's tip stands just outside the hole edge facing the callout. Returns the
/// side the callout is on.
fn check_geometry(app: &App, target: ComponentRef) -> Result<Side, String> {
    let info = *app.spotlights().first().ok_or("no spotlight is mounted")?;
    let hole = info.hole.ok_or("no hole")?;
    let callout = info.callout.ok_or("no callout")?;
    let tip = info.pointer_tip.ok_or("no arrow tip")?;
    let rect = rect_of(app, target)?;
    if !contains_rect(hole, rect) {
        return Err(format!(
            "hole {hole:?} does not contain the target {rect:?}"
        ));
    }
    if overlaps(hole, callout) {
        return Err(format!("callout {callout:?} overlaps the hole {hole:?}"));
    }
    let across = |a: f32, lo: f32, hi: f32| a >= lo && a <= hi;
    let (side, on_edge) = if callout.y >= hole.bottom() - 0.5 {
        (
            Side::Below,
            (tip.y - hole.bottom()).abs() <= TIP_REACH && across(tip.x, hole.x, hole.right()),
        )
    } else if callout.bottom() <= hole.y + 0.5 {
        (
            Side::Above,
            (hole.y - tip.y).abs() <= TIP_REACH && across(tip.x, hole.x, hole.right()),
        )
    } else if callout.x >= hole.right() - 0.5 {
        (
            Side::End,
            (tip.x - hole.right()).abs() <= TIP_REACH && across(tip.y, hole.y, hole.bottom()),
        )
    } else {
        (
            Side::Start,
            (hole.x - tip.x).abs() <= TIP_REACH && across(tip.y, hole.y, hole.bottom()),
        )
    };
    if !on_edge {
        return Err(format!(
            "arrow tip {tip:?} is not on the {side:?} edge of {hole:?}"
        ));
    }
    Ok(side)
}

/// The callout is a dialog named `name`, and the node called `target_name` is described by
/// its message.
fn check_dialog(
    tree: &A11yTreeDump,
    name: &str,
    target_name: &str,
    message: &str,
) -> Result<(), String> {
    find_by_role_name(tree, "dialog", Some(name))
        .ok_or(format!("missing dialog named {name:?}"))?;
    let target = tree_find(tree, &|n| {
        n.name.as_deref() == Some(target_name) && n.role != "dialog" && n.role != "label"
    })
    .ok_or(format!("missing target {target_name:?}"))?;
    let described = target
        .described_by
        .ok_or(format!("{target_name:?} is not described"))?;
    let body = tree_find(tree, &|n| n.id == described).ok_or("described_by points nowhere")?;
    // The relation points at the message, or at the callout body that holds it.
    if find_node(body, &|n| n.name.as_deref() == Some(message)).is_none() {
        return Err(format!("{target_name:?} is not described by {message:?}"));
    }
    Ok(())
}

fn is_dim(app: &App, p: Point) -> bool {
    app.hit_test(p)
        .and_then(|id| app.scene().node(id))
        .is_some_and(|node| node.kind == WidgetKind::SpotlightLayer)
}

fn expect_side(got: Side, want: Side) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!("callout on the {got:?} side, wanted {want:?}"))
    }
}

fn run_assertions(scenario: Scenario, app: &App, refs: Refs) -> Result<(), String> {
    let tree = a11y::dump_tree(app.scene());
    let name = scenario.callout_name().unwrap_or_default();
    let message = scenario.message();
    let corner = Point { x: 5.0, y: 5.0 };
    match scenario {
        Scenario::CalloutBelow | Scenario::ThemedDark => {
            let (target, target_name) = if scenario == Scenario::ThemedDark {
                (refs.share, "Share")
            } else {
                (refs.save, "Save")
            };
            check_dialog(&tree, name, target_name, message)?;
            for button in ["Next", "Skip"] {
                find_by_role_name(&tree, "button", Some(button))
                    .ok_or(format!("callout is missing {button:?}"))?;
            }
            expect_side(check_geometry(app, target)?, Side::Below)?;
            if !is_dim(app, corner) {
                return Err("the page is not dimmed".into());
            }
        }
        Scenario::CalloutFlipNearEdge => {
            check_dialog(&tree, name, "Help", message)?;
            expect_side(check_geometry(app, refs.help)?, Side::Above)?;
        }
        Scenario::BareHighlight => {
            let info = app.spotlights()[0];
            let hole = info.hole.ok_or("no hole")?;
            if info.callout.is_some() || info.pointer_tip.is_some() {
                return Err(format!("a bare highlight has only a hole: {info:?}"));
            }
            if tree_find(&tree, &|n| n.role == "dialog").is_some() {
                return Err("a bare highlight adds no dialog".into());
            }
            if tree_find(&tree, &|n| n.described_by.is_some()).is_some() {
                return Err("a bare highlight describes nothing".into());
            }
            if is_dim(app, corner) {
                return Err("a bare highlight must not dim".into());
            }
            if !contains_rect(hole, rect_of(app, refs.share)?) {
                return Err("the hole does not contain Share".into());
            }
        }
        Scenario::ExplainerDialog => {
            check_dialog(&tree, name, "Title", message)?;
            check_geometry(app, refs.title)?;
            if !is_dim(app, corner) {
                return Err("a modal explainer dims the page".into());
            }
        }
        Scenario::StepperExempt => {
            find_by_role_name(&tree, "dialog", Some(STEPPER_TITLE))
                .ok_or("missing the stepper dialog")?;
            for button in ["Back", "Next"] {
                find_by_role_name(&tree, "button", Some(button)).ok_or(format!("no {button:?}"))?;
            }
            let info = app.spotlights()[0];
            let hole = info.hole.ok_or("no hole")?;
            if info.callout.is_some() || info.pointer_tip.is_some() {
                return Err("the lit note has no callout".into());
            }
            if !contains_rect(hole, rect_of(app, refs.near_note)?) {
                return Err("the hole does not contain the note".into());
            }
            let dialog = app
                .find_widget(Role::Dialog, Some(STEPPER_TITLE))
                .ok_or("no stepper dialog")?;
            if is_dim(app, centre(app.scene().composited_rect(dialog))) {
                return Err("the stepper dialog is under the dim".into());
            }
            if !is_dim(app, centre(button_rect(app, "Save")?)) {
                return Err("the page is not dimmed".into());
            }
            if is_dim(app, centre(hole)) {
                return Err("the lit note takes its input from the dim".into());
            }
        }
        Scenario::MissingTarget => {
            find_by_role_name(&tree, "dialog", Some(name)).ok_or("no callout")?;
            let info = app.spotlights()[0];
            if info.hole.is_some() || info.pointer_tip.is_some() {
                return Err(format!("a missing target has no hole or arrow: {info:?}"));
            }
            let at = centre(info.callout.ok_or("no callout")?);
            let window = app
                .scene()
                .root()
                .map(|root| app.scene().composited_rect(root))
                .ok_or("no root")?;
            let (want_x, want_y) = (window.width / 2.0, window.height / 2.0);
            if (at.x - want_x).abs() > 1.0 || (at.y - want_y).abs() > 1.0 {
                return Err(format!(
                    "callout centre {at:?}, window centre ({want_x}, {want_y})"
                ));
            }
            if !is_dim(app, centre(button_rect(app, "Save")?)) {
                return Err("everything is dimmed".into());
            }
        }
        Scenario::ScrolledTarget => {
            check_dialog(&tree, name, "Note 25", message)?;
            let scroll = app
                .find_widget(Role::ScrollView, Some("Notes"))
                .ok_or("no sidebar")?;
            if app.scene().scroll_offset(scroll).y <= 0.0 {
                return Err("the sidebar did not scroll to the target".into());
            }
            let view = app.scene().composited_rect(scroll);
            if !contains_rect(view, rect_of(app, refs.far_note)?) {
                return Err("the target is outside the sidebar's viewport".into());
            }
            check_geometry(app, refs.far_note)?;
        }
    }
    Ok(())
}

// ---- CLI --------------------------------------------------------------------

#[derive(Parser, Debug)]
#[command(name = "tour", about = "schnellui spotlight and explainer gallery")]
struct Cli {
    #[arg(long, value_enum)]
    scenario: Option<Scenario>,
    #[arg(long)]
    out: Option<String>,
    #[arg(long, default_value_t = 900)]
    width: u32,
    #[arg(long, default_value_t = 620)]
    height: u32,
    #[arg(long, default_value_t = 1.0)]
    scale: f32,
    #[arg(long)]
    list: bool,
    #[arg(long)]
    all: bool,
    #[arg(long)]
    out_dir: Option<String>,
    #[arg(long)]
    manifest: Option<String>,
    #[arg(long)]
    dump_a11y: Option<String>,
    #[arg(long)]
    assert: bool,
    #[arg(long)]
    windowed: bool,
    /// Run the live event loop offscreen without opening a desktop window.
    #[arg(long, conflicts_with = "windowed")]
    headless_windowed: bool,
}

fn render_one(scenario: Scenario, cli: &Cli, out: &str) -> ExitCode {
    let tour = Tour::at(scenario);
    let (mut app, refs) = mount(&tour, scenario, cli.width, cli.height, cli.scale);
    if let Some(path) = &cli.dump_a11y {
        if let Err(error) = app.dump_a11y(path) {
            eprintln!("dump-a11y failed: {error}");
            return ExitCode::FAILURE;
        }
    }
    if cli.assert {
        if let Err(error) = run_assertions(scenario, &app, refs) {
            eprintln!("assertion failed ({}): {error}", scenario.name());
            return ExitCode::FAILURE;
        }
    }
    if let Err(error) = app.render_to_png(out) {
        eprintln!("render failed: {error}");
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
        for scenario in Scenario::iter() {
            println!("{}", scenario.name());
        }
        return ExitCode::SUCCESS;
    }
    if cli.all {
        let dir = cli.out_dir.clone().unwrap_or_else(|| ".".to_string());
        if let Err(error) = std::fs::create_dir_all(&dir) {
            eprintln!("could not create out-dir {dir:?}: {error}");
            return ExitCode::FAILURE;
        }
        let physical_width = (cli.width as f32 * cli.scale).round().max(1.0) as u32;
        let physical_height = (cli.height as f32 * cli.scale).round().max(1.0) as u32;
        let mut manifest = Vec::new();
        for scenario in Scenario::iter() {
            let out = format!("{dir}/{}.png", scenario.name());
            let code = render_one(scenario, &cli, &out);
            if code != ExitCode::SUCCESS {
                return code;
            }
            manifest.push(format!(
                "{{\"scenario\":\"{}\",\"path\":\"{out}\",\"width\":{physical_width},\"height\":{physical_height}}}",
                scenario.name()
            ));
        }
        if let Some(path) = &cli.manifest {
            if let Err(error) = std::fs::write(path, format!("[{}]", manifest.join(","))) {
                eprintln!("manifest write failed: {error}");
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }
    let Some(scenario) = cli.scenario else {
        eprintln!("one of --scenario, --list, or --all is required");
        return ExitCode::FAILURE;
    };
    if cli.windowed || cli.headless_windowed {
        let tour = Tour::at(scenario);
        let app = scenario_app(&tour, scenario, cli.width, cli.height, cli.scale);
        return match app
            .run_windowed_with_viewport("schnellui tour", remount_hook(tour, scenario, cli.scale))
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("windowed run failed: {error}");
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
    use schnellui::a11y::accesskit_reexport::{Action, ActionRequest, TreeId};
    use schnellui::UiKey;

    #[test]
    fn every_scenario_passes_its_assertions() {
        for scenario in Scenario::iter() {
            let tour = Tour::at(scenario);
            let (app, refs) = mount(&tour, scenario, 900, 620, 1.0);
            run_assertions(scenario, &app, refs)
                .unwrap_or_else(|e| panic!("{}: {e}", scenario.name()));
        }
    }

    fn click(app: &mut App, name: &str) -> bool {
        let id = app
            .find_widget(Role::Button, Some(name))
            .unwrap_or_else(|| panic!("missing button {name:?}"));
        app.dispatch_action(&ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: a11y::to_access_id(id),
            data: None,
        })
    }

    #[test]
    fn next_and_back_step_through_the_scenarios() {
        let tour = Tour::at(Scenario::CalloutBelow);
        let mut app = scenario_app(&tour, Scenario::CalloutBelow, 900, 620, 1.0);
        assert!(click(&mut app, "Next"));
        assert!(tour.take_remount());
        assert_eq!(tour.step(), Some(Scenario::CalloutFlipNearEdge));
        let mut app = scenario_app(&tour, Scenario::CalloutFlipNearEdge, 900, 620, 1.0);
        assert!(click(&mut app, "Back"));
        assert_eq!(tour.step(), Some(Scenario::CalloutBelow));
        assert!(tour.take_remount());
    }

    #[test]
    fn skip_and_escape_end_the_tour() {
        let tour = Tour::at(Scenario::CalloutBelow);
        let mut app = scenario_app(&tour, Scenario::CalloutBelow, 900, 620, 1.0);
        assert!(click(&mut app, "Skip"));
        assert_eq!(tour.step(), None);
        let live = live_app(&tour, Scenario::CalloutBelow, 900, 620, 1.0);
        assert!(live.spotlights().is_empty());

        let tour = Tour::at(Scenario::ThemedDark);
        let mut app = scenario_app(&tour, Scenario::ThemedDark, 900, 620, 1.0);
        assert!(app.dispatch_key(UiKey::Escape));
        assert_eq!(tour.step(), None);
    }

    #[test]
    fn the_last_step_ends_the_tour_with_done() {
        let tour = Tour::at(Scenario::ScrolledTarget);
        let mut app = scenario_app(&tour, Scenario::ScrolledTarget, 900, 620, 1.0);
        assert!(click(&mut app, "Done"));
        assert_eq!(tour.step(), None);
    }
}
