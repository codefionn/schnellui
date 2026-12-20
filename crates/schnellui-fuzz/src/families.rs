//! More widget families: a searchable combo box, a sign-in form with a
//! password field, splitters, a tab strip that reorders and docks, a
//! spotlight tour, stacked modal dialogs, list rows, status controls,
//! responsive breakpoints and a terminal grid.
//!
//! Each keeps its state outside the view (in signals, or in shared cells
//! that a remount reads), so a theme rebuild or a remount draws the same
//! state again.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use schnellui::a11y::{A11yNodeDump, Role};
use schnellui::layout::Align;
use schnellui::scene::{Color, ComponentRef, Size};
use schnellui::signal::create_signal;
use schnellui::widgets::{
    Badge, Button, Checkbox, Column, ComboBox, ContextMenuItem, Dialog, Divider, DockArea,
    DockPosition, DropdownOption, Form, Link, ListRow, LoadingSpinner, Pad, PasswordInput,
    ProgressBar, Radio, ResponsiveQuery, Row, Slider, Splitter, Spotlight, Stack, Switch, Tab,
    TabBar, TerminalGrid, TerminalGridModel, TerminalGridPoint, Text, TextInput, Theme, View,
    WrapMode,
};
use schnellui::{App, Remount, ThemeMode, WindowUpdate};

use crate::components::{
    at_most_one, clean_text, click, exactly_one, has, host, nodes, retype, walk, Component, Mount,
};
use crate::{HeadlessHost, HostKey};

/// Mounts `view` as a themed app that the window host remounts whenever
/// `dirty` is set, as an application with a store does after a change of
/// structure (a tab added, a dialog opened).
fn remounting<V: View + 'static>(
    view: impl Fn() -> V + Clone + 'static,
    dirty: Rc<Cell<bool>>,
    mount: &Mount,
    reason: &'static str,
) -> HeadlessHost {
    let mut host = {
        let view = view.clone();
        host(view, mount)
    };
    let (scale, animate) = (mount.scale, mount.animate);
    host.set_remount(move |size: Size, theme: Theme| {
        if !dirty.replace(false) {
            return None;
        }
        let view = view.clone();
        let mut app = App::mount_themed_with_size_scaled(
            ThemeMode::Fixed(theme),
            view,
            size.width as u32,
            size.height as u32,
            scale,
        );
        app.apply_reduced_motion(!animate);
        Some(WindowUpdate::Remount(Box::new(Remount::new(app, reason))))
    });
    host
}

fn expanded(app: &App, role: Role, name: &str) -> bool {
    nodes(app, role)
        .iter()
        .any(|n| n.name.as_deref() == Some(name) && has(n, "expanded"))
}

fn named(app: &App, role: Role, name: &str) -> bool {
    nodes(app, role)
        .iter()
        .any(|n| n.name.as_deref() == Some(name))
}

/// Whether `inner` is `outer` or lies inside it.
fn contains(outer: &A11yNodeDump, inner: u64) -> bool {
    let mut all = Vec::new();
    walk(outer, &mut all);
    all.iter().any(|n| n.id == inner)
}

/// While a modal dialog is up, keyboard focus is inside the topmost one, or
/// nowhere: Tab, a click on the page behind or a remount must not hand it to
/// a control the dialog covers.
fn focus_inside_modal(app: &App) -> Result<(), String> {
    let tree = schnellui::a11y::dump_tree(app.scene());
    let Some(root) = &tree.root else {
        return Ok(());
    };
    let mut all = Vec::new();
    walk(root, &mut all);
    let Some(focused) = all.iter().find(|n| has(n, "focused")) else {
        return Ok(());
    };
    let modal = all.iter().rev().find(|n| {
        (n.role == Role::Dialog.label() || n.role == Role::AlertDialog.label()) && has(n, "modal")
    });
    match modal {
        Some(dialog) if !contains(dialog, focused.id) => Err(format!(
            "{} {:?} has focus behind the modal {:?}",
            focused.role, focused.name, dialog.name
        )),
        _ => Ok(()),
    }
}

// --- combo box ---------------------------------------------------------------

const FONTS: [&str; 5] = ["Mono", "Sans", "Serif", "Slab", "Script"];

/// `value` is the text in the field, typed or picked. `chosen` is the
/// last value picked or accepted, the one the list marks selected. Typing
/// changes the text without a rebuild, so the list must not follow it:
/// a rebuild for another reason (a theme change, which the hosts of the
/// animation oracle run at different times) would mark a different row
/// than the one on screen, and keys acting on the list would diverge.
#[derive(Clone, Default)]
struct Combo {
    open: bool,
    value: String,
    chosen: String,
}

fn combobox_view(state: Rc<RefCell<Combo>>, dirty: Rc<Cell<bool>>) -> impl View {
    let now = state.borrow().clone();
    let mut combo = ComboBox::new(now.value.clone())
        .label("Font")
        .open(now.open)
        .allow_free_text(true)
        .max_popup_height(120.0);
    for label in FONTS {
        let (state, dirty) = (state.clone(), dirty.clone());
        combo = combo.option(
            DropdownOption::new(label)
                .selected(now.chosen == label)
                .on_select(move || {
                    *state.borrow_mut() = Combo {
                        open: false,
                        value: label.into(),
                        chosen: label.into(),
                    };
                    dirty.set(true);
                }),
        );
    }
    let (toggle_state, toggle_dirty) = (state.clone(), dirty.clone());
    let input_state = state.clone();
    let (free_state, free_dirty) = (state.clone(), dirty.clone());
    combo = combo
        .on_toggle(move || {
            let mut combo = toggle_state.borrow_mut();
            combo.open = !combo.open;
            toggle_dirty.set(true);
        })
        .on_input(move |v: &str| input_state.borrow_mut().value = v.to_owned())
        .on_accept_free_text(move |v: &str| {
            *free_state.borrow_mut() = Combo {
                open: false,
                value: v.to_owned(),
                chosen: v.to_owned(),
            };
            free_dirty.set(true);
        });
    Pad::all(16.0).child(
        Column::new()
            .gap(10.0)
            .child(Text::new("Typeface"))
            .child(combo)
            .child(Button::new("Apply")),
    )
}

fn combobox(mount: &Mount) -> HeadlessHost {
    let state = Rc::new(RefCell::new(Combo {
        open: false,
        value: "Sans".into(),
        chosen: "Sans".into(),
    }));
    let dirty = Rc::new(Cell::new(false));
    let view = {
        let dirty = dirty.clone();
        move || combobox_view(state.clone(), dirty.clone())
    };
    remounting(view, dirty, mount, "combobox")
}

fn combobox_close(host: &mut HeadlessHost) {
    for _ in 0..3 {
        if !expanded(host.app(), Role::ComboBox, "Font") {
            return;
        }
        crate::components::focus(host, Role::ComboBox, Some("Font"));
        host.key(&HostKey::Escape, false, false);
    }
}

fn combobox_canonical(host: &mut HeadlessHost) {
    combobox_close(host);
    retype(host, Role::ComboBox, Some("Font"), "Mono");
    combobox_close(host);
}

fn combobox_check(app: &App) -> Result<(), String> {
    clean_text(app)?;
    let open = nodes(app, Role::ComboBox)
        .iter()
        .any(|n| has(n, "expanded"));
    let options = nodes(app, Role::ListBoxOption).len();
    if !open && options > 0 {
        return Err(format!(
            "the combo box reads collapsed but shows {options} options"
        ));
    }
    at_most_one(app, Role::ListBoxOption, "selected")
}

pub const COMBOBOX: Component = Component {
    name: "combobox",
    size: (360, 300),
    mount: combobox,
    canonical: Some(combobox_canonical),
    check: combobox_check,
};

// --- a sign-in form with a password ------------------------------------------

fn signin(mount: &Mount) -> HeadlessHost {
    let user = create_signal(String::from("ana"));
    let secret = create_signal(String::from("hunter2"));
    let remember = create_signal(false);
    let sent = create_signal(0u32);
    host(
        move || {
            Pad::all(16.0).child(
                Form::new()
                    .label("Sign in")
                    .gap(10.0)
                    .on_submit(move || sent.set(sent.get() + 1))
                    .child(
                        TextInput::new(user.get())
                            .label("User")
                            .required(true)
                            .on_input(move |v: &str| user.set(v.to_owned())),
                    )
                    .child(
                        PasswordInput::new(secret.get())
                            .label("Password")
                            .required(true)
                            .on_input(move |v: &str| secret.set(v.to_owned())),
                    )
                    .child(
                        Row::new()
                            .gap(8.0)
                            .align(Align::Center)
                            .child(
                                Checkbox::new(remember.get())
                                    .name("Remember me")
                                    .on_toggle(move |on| remember.set(on)),
                            )
                            .child(Text::new("Remember me")),
                    )
                    .child(Button::new("Sign in").submit())
                    .child(Text::dynamic(move || format!("sent {}", sent.get()))),
            )
        },
        mount,
    )
}

/// A password field reads as dots, whatever was typed, pasted or composed.
fn signin_check(app: &App) -> Result<(), String> {
    clean_text(app)?;
    for node in nodes(app, Role::PasswordInput) {
        let value = node.value.unwrap_or_default();
        if value.chars().any(|c| c != '•') {
            return Err(format!(
                "the password field tells assistive technology {value:?}"
            ));
        }
    }
    Ok(())
}

pub const SIGNIN: Component = Component {
    name: "signin",
    size: (360, 320),
    mount: signin,
    canonical: None,
    check: signin_check,
};

// --- splitters ---------------------------------------------------------------

#[derive(Clone, Copy)]
struct Split {
    left: f32,
    top: f32,
}

const SPLIT: Split = Split {
    left: 150.0,
    top: 90.0,
};

fn splitter_view(
    state: Rc<Cell<Split>>,
    dirty: Rc<Cell<bool>>,
    draft: schnellui::signal::Signal<String>,
) -> impl View {
    let now = state.get();
    let line = Color::rgb(0x88, 0x8a, 0x99);
    let guide = Color::rgb(0x33, 0x66, 0xcc);
    let (reset_state, reset_dirty) = (state.clone(), dirty.clone());
    let (left_state, left_dirty) = (state.clone(), dirty.clone());
    let (top_state, top_dirty) = (state.clone(), dirty.clone());
    Pad::all(12.0).child(
        Column::new()
            .gap(8.0)
            .child(
                Row::new()
                    .gap(8.0)
                    .align(Align::Center)
                    .child(Button::new("Reset").on_click(move || {
                        reset_state.set(SPLIT);
                        reset_dirty.set(true);
                    }))
                    .child(Text::new(format!(
                        "left {:.0} top {:.0}",
                        now.left, now.top
                    ))),
            )
            .child(
                Row::new()
                    .child(
                        Column::new()
                            .size(now.left, 200.0)
                            .gap(6.0)
                            .child(Text::new("Files"))
                            .child(Button::new("Open")),
                    )
                    .child(
                        Splitter::new(
                            "Resize panes",
                            Size {
                                width: 8.0,
                                height: 200.0,
                            },
                            true,
                        )
                        .line(2.0, line, guide)
                        .grip(line)
                        .range(now.left - 60.0, 300.0 - now.left)
                        .on_resize(move |d| {
                            let s = left_state.get();
                            left_state.set(Split {
                                left: (s.left + d).clamp(60.0, 300.0),
                                ..s
                            });
                            left_dirty.set(true);
                        }),
                    )
                    .child(
                        Column::new()
                            .gap(4.0)
                            .child(
                                Column::new()
                                    .size(220.0, now.top)
                                    .child(Text::new("Editor"))
                                    .child(
                                        TextInput::new(draft.get())
                                            .label("Draft")
                                            .on_input(move |v: &str| draft.set(v.to_owned())),
                                    ),
                            )
                            .child(
                                Splitter::new(
                                    "Resize editor",
                                    Size {
                                        width: 220.0,
                                        height: 8.0,
                                    },
                                    false,
                                )
                                .line(2.0, line, guide)
                                .range(now.top - 40.0, 160.0 - now.top)
                                .on_resize(move |d| {
                                    let s = top_state.get();
                                    top_state.set(Split {
                                        top: (s.top + d).clamp(40.0, 160.0),
                                        ..s
                                    });
                                    top_dirty.set(true);
                                }),
                            )
                            .child(Text::new("Console")),
                    ),
            ),
    )
}

fn splitter(mount: &Mount) -> HeadlessHost {
    let state = Rc::new(Cell::new(SPLIT));
    let dirty = Rc::new(Cell::new(false));
    let draft = create_signal(String::from("draft"));
    let view = {
        let dirty = dirty.clone();
        move || splitter_view(state.clone(), dirty.clone(), draft)
    };
    remounting(view, dirty, mount, "splitter")
}

pub const SPLITTER: Component = Component {
    name: "splitter",
    size: (520, 300),
    mount: splitter,
    canonical: Some(|host| {
        click(host, Role::Button, "Reset");
        retype(host, Role::TextInput, Some("Draft"), "draft");
    }),
    check: clean_text,
};

// --- a tab strip that reorders, closes and docks -----------------------------

const PANES: [&str; 4] = ["Pulse", "Focus", "Notes", "Agent"];

#[derive(Clone)]
struct Dock {
    tabs: Vec<&'static str>,
    active: &'static str,
    docked: Option<DockPosition>,
}

fn fresh_dock() -> Dock {
    Dock {
        tabs: PANES.to_vec(),
        active: PANES[0],
        docked: None,
    }
}

fn dock_view(state: Rc<RefCell<Dock>>, dirty: Rc<Cell<bool>>) -> impl View {
    let now = state.borrow().clone();
    let (reorder_state, reorder_dirty) = (state.clone(), dirty.clone());
    let mut bar = TabBar::new().gap(4.0).on_reorder(move |from, to| {
        let mut dock = reorder_state.borrow_mut();
        if from < dock.tabs.len() && to < dock.tabs.len() && from != to {
            let tab = dock.tabs.remove(from);
            dock.tabs.insert(to, tab);
            reorder_dirty.set(true);
        }
    });
    for &label in &now.tabs {
        let (select_state, select_dirty) = (state.clone(), dirty.clone());
        let (close_state, close_dirty) = (state.clone(), dirty.clone());
        bar = bar.child(
            Tab::new(label)
                .selected(now.active == label)
                .on_select(move || {
                    select_state.borrow_mut().active = label;
                    select_dirty.set(true);
                })
                .on_drag_start(|| {})
                .on_drag_end(|_| {})
                .on_close(move || {
                    let mut dock = close_state.borrow_mut();
                    if dock.tabs.len() > 1 {
                        dock.tabs.retain(|&t| t != label);
                        if dock.active == label {
                            dock.active = dock.tabs[0];
                        }
                        close_dirty.set(true);
                    }
                }),
        );
    }
    let (dock_state, dock_dirty) = (state.clone(), dirty.clone());
    let (reset_state, reset_dirty) = (state.clone(), dirty.clone());
    Pad::all(12.0).child(
        Column::new()
            .gap(8.0)
            .child(Button::new("Reset").on_click(move || {
                *reset_state.borrow_mut() = fresh_dock();
                reset_dirty.set(true);
            }))
            .child(bar)
            .child(
                DockArea::new("Dock")
                    .size(320.0, 140.0)
                    .on_dock(move |position| {
                        dock_state.borrow_mut().docked = Some(position);
                        dock_dirty.set(true);
                    })
                    .child(Text::new(format!("{} {:?}", now.active, now.docked))),
            ),
    )
}

fn dock(mount: &Mount) -> HeadlessHost {
    let state = Rc::new(RefCell::new(fresh_dock()));
    let dirty = Rc::new(Cell::new(false));
    let view = {
        let dirty = dirty.clone();
        move || dock_view(state.clone(), dirty.clone())
    };
    remounting(view, dirty, mount, "dock")
}

pub const DOCK: Component = Component {
    name: "dock",
    size: (440, 280),
    mount: dock,
    canonical: Some(|host| click(host, Role::Button, "Reset")),
    check: |app| exactly_one(app, Role::Tab, "selected"),
};

// --- a spotlight tour ----------------------------------------------------------

const STEPS: [&str; 3] = ["Save often", "Share it", "Name it"];

fn tour_view(
    step: Rc<Cell<Option<usize>>>,
    dirty: Rc<Cell<bool>>,
    refs: [ComponentRef; 3],
    title: schnellui::signal::Signal<String>,
) -> impl View {
    let go = |to: Option<usize>| {
        let (step, dirty) = (step.clone(), dirty.clone());
        move || {
            step.set(to);
            dirty.set(true);
        }
    };
    let page = Pad::all(12.0).child(
        Column::new()
            .gap(10.0)
            .child(
                Row::new()
                    .gap(8.0)
                    .child(Button::new("Save").with_ref(refs[0]))
                    .child(Button::new("Share").with_ref(refs[1]))
                    .child(Button::new("Start tour").on_click(go(Some(0)))),
            )
            .child(
                TextInput::new(title.get())
                    .label("Title")
                    .on_input(move |v: &str| title.set(v.to_owned()))
                    .with_ref(refs[2]),
            )
            .child(Text::new("Notes for the trip, packed and checked.").wrap(WrapMode::Word)),
    );
    let mut stack = Stack::new().fill().child(page);
    if let Some(i) = step.get() {
        let mut controls = Row::new().gap(8.0);
        if i > 0 {
            controls = controls.child(Button::new("Back").on_click(go(Some(i - 1))));
        }
        controls = if i + 1 < STEPS.len() {
            controls.child(Button::new("Next").on_click(go(Some(i + 1))))
        } else {
            controls.child(Button::new("Done").on_click(go(None)))
        };
        stack = stack.child(
            Spotlight::new(refs[i])
                .title(STEPS[i])
                .message("A short note about this control.")
                .child(controls)
                .on_dismiss(go(None)),
        );
    }
    stack
}

fn tour(mount: &Mount) -> HeadlessHost {
    let step = Rc::new(Cell::new(Some(0)));
    let dirty = Rc::new(Cell::new(false));
    let refs = [
        ComponentRef::new(),
        ComponentRef::new(),
        ComponentRef::new(),
    ];
    let title = create_signal(String::from("Trip"));
    let view = {
        let dirty = dirty.clone();
        move || tour_view(step.clone(), dirty.clone(), refs, title)
    };
    remounting(view, dirty, mount, "tour")
}

fn tour_canonical(host: &mut HeadlessHost) {
    for _ in 0..4 {
        if named(host.app(), Role::Button, "Done") {
            click(host, Role::Button, "Done");
        } else if named(host.app(), Role::Button, "Next") {
            click(host, Role::Button, "Next");
        }
    }
    retype(host, Role::TextInput, Some("Title"), "Trip");
    click(host, Role::Button, "Start tour");
}

pub const TOUR: Component = Component {
    name: "tour",
    size: (520, 340),
    mount: tour,
    canonical: Some(tour_canonical),
    check: |app| {
        clean_text(app)?;
        let open = STEPS.iter().filter(|s| named(app, Role::Dialog, s)).count();
        if open > 1 {
            return Err(format!("{open} tour steps show at once"));
        }
        focus_inside_modal(app)
    },
};

// --- stacked modal dialogs ---------------------------------------------------

fn modal_view(
    open: Rc<Cell<u8>>,
    dirty: Rc<Cell<bool>>,
    name: schnellui::signal::Signal<String>,
    sync: schnellui::signal::Signal<bool>,
    search: schnellui::signal::Signal<String>,
) -> impl View {
    let set = |to: u8| {
        let (open, dirty) = (open.clone(), dirty.clone());
        move || {
            open.set(to);
            dirty.set(true);
        }
    };
    let page = Pad::all(16.0).child(
        Column::new()
            .gap(10.0)
            .child(Button::new("Open settings").on_click(set(1)))
            .child(
                TextInput::new(search.get())
                    .label("Search")
                    .on_input(move |v: &str| search.set(v.to_owned())),
            )
            .child(Text::new("Page body under the dialogs.")),
    );
    let mut stack = Stack::new().fill().child(page);
    if open.get() >= 1 {
        stack = stack.child(
            Dialog::new("Settings")
                .width(300.0)
                .on_dismiss(set(0))
                .child(
                    TextInput::new(name.get())
                        .label("Name")
                        .on_input(move |v: &str| name.set(v.to_owned())),
                )
                .child(
                    Row::new()
                        .gap(8.0)
                        .align(Align::Center)
                        .child(
                            Switch::new(sync.get())
                                .name("Sync")
                                .on_toggle(move |on| sync.set(on)),
                        )
                        .child(Text::new("Sync")),
                )
                .child(
                    Row::new()
                        .gap(8.0)
                        .child(Button::new("Delete").on_click(set(2)))
                        .child(Button::new("Close").on_click(set(0))),
                ),
        );
    }
    if open.get() == 2 {
        stack = stack.child(
            Dialog::new("Delete everything?")
                .alert()
                .persistent()
                .width(260.0)
                .child(Text::new("This cannot be undone.").wrap(WrapMode::Word))
                .child(
                    Row::new()
                        .gap(8.0)
                        .child(Button::new("Cancel").on_click(set(1)))
                        .child(Button::new("Delete now").on_click(set(0))),
                ),
        );
    }
    stack
}

fn modal(mount: &Mount) -> HeadlessHost {
    let open = Rc::new(Cell::new(1u8));
    let dirty = Rc::new(Cell::new(false));
    let name = create_signal(String::from("Ana"));
    let sync = create_signal(true);
    let search = create_signal(String::new());
    let view = {
        let dirty = dirty.clone();
        move || modal_view(open.clone(), dirty.clone(), name, sync, search)
    };
    remounting(view, dirty, mount, "modal")
}

fn modal_canonical(host: &mut HeadlessHost) {
    for _ in 0..4 {
        if named(host.app(), Role::Button, "Cancel") {
            click(host, Role::Button, "Cancel");
        } else if named(host.app(), Role::Button, "Close") {
            click(host, Role::Button, "Close");
        }
    }
    retype(host, Role::TextInput, Some("Search"), "");
    click(host, Role::Button, "Open settings");
    retype(host, Role::TextInput, Some("Name"), "Ana");
}

pub const MODAL: Component = Component {
    name: "modal",
    size: (440, 320),
    mount: modal,
    canonical: Some(modal_canonical),
    check: |app| {
        clean_text(app)?;
        focus_inside_modal(app)
    },
};

// --- list rows -----------------------------------------------------------------

const ROWS: [(&str, &str, &str); 4] = [
    ("Inbox", "12 unread", "now"),
    ("Drafts", "2 waiting", "1h"),
    (
        "Archive with a long name that needs cutting",
        "old mail",
        "3d",
    ),
    ("Spam", "empty", "—"),
];

fn list_rows_view(
    chosen: Rc<Cell<usize>>,
    dirty: Rc<Cell<bool>>,
    pins: schnellui::signal::Signal<u32>,
) -> impl View {
    let mut column = Column::new().gap(2.0).width(320.0);
    for (i, (title, subtitle, trailing)) in ROWS.into_iter().enumerate() {
        let (chosen_row, dirty_row) = (chosen.clone(), dirty.clone());
        column = column.child(
            ListRow::new(title)
                .subtitle(subtitle)
                .trailing(trailing)
                .selected(chosen.get() == i)
                .tooltip(format!("Open {title}"))
                .on_click(move || {
                    chosen_row.set(i);
                    dirty_row.set(true);
                })
                .context_menu_item(
                    ContextMenuItem::new("Pin").on_select(move || pins.set(pins.get() + 1)),
                ),
        );
    }
    Pad::all(12.0).child(
        Column::new()
            .gap(8.0)
            .child(Text::dynamic(move || format!("pins {}", pins.get())))
            .child(column),
    )
}

fn list_rows(mount: &Mount) -> HeadlessHost {
    let chosen = Rc::new(Cell::new(0usize));
    let dirty = Rc::new(Cell::new(false));
    let pins = create_signal(0u32);
    let view = {
        let dirty = dirty.clone();
        move || list_rows_view(chosen.clone(), dirty.clone(), pins)
    };
    remounting(view, dirty, mount, "list_rows")
}

pub const LIST_ROWS: Component = Component {
    name: "list_rows",
    size: (360, 320),
    mount: list_rows,
    canonical: None,
    check: |app| at_most_one(app, Role::Button, "selected"),
};

// --- status controls -----------------------------------------------------------

const LEVELS: [&str; 3] = ["Low", "Mid", "High"];

#[derive(Clone, Copy)]
struct Status {
    level: f32,
    mode: usize,
    on: bool,
}

const STATUS: Status = Status {
    level: 40.0,
    mode: 0,
    on: false,
};

fn status_view(state: Rc<Cell<Status>>, dirty: Rc<Cell<bool>>) -> impl View {
    let now = state.get();
    let change = |f: fn(Status, f32) -> Status| {
        let (state, dirty) = (state.clone(), dirty.clone());
        move |v: f32| {
            state.set(f(state.get(), v));
            dirty.set(true);
        }
    };
    let mut radios = Column::new().gap(4.0);
    for (i, label) in LEVELS.into_iter().enumerate() {
        let (state, dirty) = (state.clone(), dirty.clone());
        radios = radios.child(
            Row::new()
                .gap(6.0)
                .align(Align::Center)
                .child(
                    Radio::new(now.mode == i)
                        .name(label)
                        .arrows_select(true)
                        .on_select(move || {
                            state.set(Status {
                                mode: i,
                                ..state.get()
                            });
                            dirty.set(true);
                        }),
                )
                .child(Text::new(label)),
        );
    }
    let on_level = change(|s, v| Status { level: v, ..s });
    let on_switch = change(|s, v| Status { on: v > 0.5, ..s });
    let (reset_state, reset_dirty) = (state.clone(), dirty.clone());
    Pad::all(12.0).child(
        Column::new()
            .gap(10.0)
            .child(
                Row::new()
                    .gap(8.0)
                    .align(Align::Center)
                    .child(Badge::new("BETA"))
                    .child(
                        LoadingSpinner::new()
                            .animated(false)
                            .phase(3)
                            .name("Syncing"),
                    )
                    .child(Link::new("Reset").on_click(move || {
                        reset_state.set(STATUS);
                        reset_dirty.set(true);
                    })),
            )
            .child(
                Slider::new(now.level, 0.0, 100.0)
                    .step(5.0)
                    .name("Level")
                    .on_change(on_level),
            )
            .child(ProgressBar::new(now.level, 0.0, 100.0).name("Progress"))
            .child(Divider::new())
            .child(radios)
            .child(
                Row::new()
                    .gap(8.0)
                    .align(Align::Center)
                    .child(
                        Switch::new(now.on)
                            .name("Wi-Fi")
                            .on_toggle(move |on| on_switch(if on { 1.0 } else { 0.0 })),
                    )
                    .child(Text::new("Wi-Fi")),
            ),
    )
}

fn status(mount: &Mount) -> HeadlessHost {
    let state = Rc::new(Cell::new(STATUS));
    let dirty = Rc::new(Cell::new(false));
    let view = {
        let dirty = dirty.clone();
        move || status_view(state.clone(), dirty.clone())
    };
    remounting(view, dirty, mount, "status")
}

/// The progress bar shows the level the slider is at, and one level is
/// chosen.
fn status_check(app: &App) -> Result<(), String> {
    let value = |role: Role| {
        nodes(app, role)
            .first()
            .and_then(|n| n.value.clone())
            .unwrap_or_default()
    };
    let (slider, progress) = (value(Role::Slider), value(Role::ProgressIndicator));
    let number = |s: &str| {
        s.trim_end_matches('%')
            .split_whitespace()
            .next()
            .and_then(|n| n.parse::<f32>().ok())
    };
    if let (Some(a), Some(b)) = (number(&slider), number(&progress)) {
        if (a - b).abs() > 0.01 {
            return Err(format!(
                "the slider reads {slider:?} but the progress bar {progress:?}"
            ));
        }
    }
    exactly_one(app, Role::Radio, "checked")
}

pub const STATUS_CONTROLS: Component = Component {
    name: "status",
    size: (360, 360),
    mount: status,
    canonical: Some(|host| {
        crate::components::act(
            host,
            schnellui::accesskit_action::Action::Click,
            Role::Link,
            Some("Reset"),
        );
    }),
    check: status_check,
};

// --- responsive breakpoints ----------------------------------------------------

fn responsive(mount: &Mount) -> HeadlessHost {
    let card = ComponentRef::new();
    host(
        move || {
            use schnellui::widgets::View as _;
            Pad::all(12.0).child(
                Column::new()
                    .gap(10.0)
                    .child(
                        Row::new()
                            .gap(8.0)
                            .child(
                                Button::new("Export")
                                    .show_when(ResponsiveQuery::viewport().min_width(420.0)),
                            )
                            .child(
                                Button::new("Menu")
                                    .tooltip("More actions")
                                    .show_when(ResponsiveQuery::viewport().max_width(419.0)),
                            )
                            .child(Button::new("Print").tooltip("Print the page")),
                    )
                    .child(
                        Column::new()
                            .fill()
                            .gap(6.0)
                            .child(
                                Text::new("Wide card")
                                    .show_when(ResponsiveQuery::component(card).min_width(300.0)),
                            )
                            .child(
                                Text::new("Narrow card")
                                    .show_when(ResponsiveQuery::component(card).max_width(299.0)),
                            )
                            .with_ref(card),
                    )
                    .child(
                        Text::new(
                            "A paragraph long enough to wrap onto a second line in a narrow window.",
                        )
                        .wrap(WrapMode::Word),
                    ),
            )
        },
        mount,
    )
}

/// Each breakpoint twin shows exactly when the viewport's width meets its
/// inclusive bound. A scale factor makes logical widths fractional, so a
/// width between 419 and 420 shows neither.
fn responsive_check(app: &App) -> Result<(), String> {
    let width = app.size().width;
    for (name, wanted) in [("Export", width >= 420.0), ("Menu", width <= 419.0)] {
        if named(app, Role::Button, name) != wanted {
            return Err(format!(
                "{name} {} at a viewport {width} wide",
                if wanted { "is missing" } else { "shows" }
            ));
        }
    }
    Ok(())
}

pub const RESPONSIVE: Component = Component {
    name: "responsive",
    size: (480, 260),
    mount: responsive,
    canonical: Some(|_| {}),
    check: responsive_check,
};

// --- a terminal grid -----------------------------------------------------------

const SCREEN: [&str; 6] = [
    "$ ls",
    "Cargo.toml  src  tests",
    "$ cargo test",
    "running 3 tests",
    "test ok ... 3 passed",
    "$ ",
];

fn terminal(mount: &Mount) -> HeadlessHost {
    host(
        || {
            let mut model = TerminalGridModel::new(32, SCREEN.len());
            for (row, line) in SCREEN.iter().enumerate() {
                for (column, c) in line.chars().enumerate() {
                    if let Some(cell) = model.cell_mut(TerminalGridPoint::new(row, column)) {
                        cell.grapheme = c.to_string().into();
                    }
                }
            }
            Pad::all(12.0).child(
                Column::new()
                    .gap(8.0)
                    .child(Button::new("Clear"))
                    .child(TerminalGrid::new(model).label("Shell")),
            )
        },
        mount,
    )
}

pub const TERMINAL: Component = Component {
    name: "terminal",
    size: (360, 240),
    mount: terminal,
    canonical: None,
    check: clean_text,
};
