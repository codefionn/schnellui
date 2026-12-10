//! The menu of the app's taskbar button or dock icon: a jump list on
//! Windows, the dock menu on macOS.
//!
//! An app describes the menu as a [`JumpList`]: loose tasks first, then
//! named categories of tasks, such as favourite places. [`JumpListSession::show`]
//! hands it to the system and returns at once; [`JumpListSession::update`]
//! replaces it. [`App::jump_list`](crate::App::jump_list) wraps this for the
//! window host.
//!
//! The two systems deliver a chosen task differently:
//!
//! - **Windows** keeps the jump list with the app's taskbar button and Start
//!   entry, also while the app is not running. Each task is a shortcut that
//!   starts the program again with [`JumpList::launch_args`] and the task's
//!   id. The new process hands the id to the running one over the single
//!   instance channel ([`claim_instance`](super::claim_instance)) and ends;
//!   when no process runs, it starts the app. Tasks marked
//!   [`JumpTask::running_only`] leave the list when the session ends.
//!   Windows shows no check marks: a task's label says what it does.
//! - **macOS** asks for the dock menu when the user opens it, so it is
//!   always current. A chosen task arrives as [`JumpListEvent::Task`] on the
//!   main thread. The dock menu exists only while the app runs.
//! - Other targets have no backend: [`JumpListSession::supported`] is
//!   `false` and showing reports [`JumpListError::Unsupported`]. Linux
//!   desktops read fixed actions from the app's `.desktop` file
//!   (`[Desktop Action …]` groups) instead, which start the program the same
//!   way Windows tasks do.

use std::fmt;
use std::sync::{Arc, Mutex};

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[path = "unsupported.rs"]
mod imp;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod imp;

/// One entry of a jump list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpTask {
    id: String,
    label: String,
    description: String,
    running_only: bool,
}

impl JumpTask {
    /// A task named `id`, shown as `label`. The id goes on a command line
    /// on Windows, so keep it short; any text works.
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: String::new(),
            running_only: false,
        }
    }

    /// The tooltip of the task where the system shows one (Windows).
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Takes the task out of the list when the session ends, for tasks that
    /// act on the running app (mute a call) rather than start something.
    /// Matters on Windows, which keeps a jump list after the app quits.
    #[must_use]
    pub fn running_only(mut self) -> Self {
        self.running_only = true;
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn description_text(&self) -> &str {
        &self.description
    }

    pub fn is_running_only(&self) -> bool {
        self.running_only
    }
}

/// A named group of tasks, shown under its title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpCategory {
    title: String,
    tasks: Vec<JumpTask>,
}

impl JumpCategory {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            tasks: Vec::new(),
        }
    }

    /// Adds a task at the end.
    #[must_use]
    pub fn task(mut self, task: JumpTask) -> Self {
        self.tasks.push(task);
        self
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn tasks(&self) -> &[JumpTask] {
        &self.tasks
    }
}

/// What the menu of the taskbar button or dock icon holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JumpList {
    launch_args: Vec<String>,
    tasks: Vec<JumpTask>,
    categories: Vec<JumpCategory>,
}

impl JumpList {
    /// An empty list. An empty list shown clears the system's.
    pub fn new() -> Self {
        Self::default()
    }

    /// The arguments a task's shortcut starts the program with, before the
    /// task's id, such as `["--action"]`. Windows only.
    #[must_use]
    pub fn launch_args<S: Into<String>>(mut self, args: impl IntoIterator<Item = S>) -> Self {
        self.launch_args = args.into_iter().map(Into::into).collect();
        self
    }

    /// Adds a loose task, shown before the categories (under "Tasks" on
    /// Windows).
    #[must_use]
    pub fn task(mut self, task: JumpTask) -> Self {
        self.tasks.push(task);
        self
    }

    /// Adds a category. An empty one is left out.
    #[must_use]
    pub fn category(mut self, category: JumpCategory) -> Self {
        self.categories.push(category);
        self
    }

    pub fn launch_arguments(&self) -> &[String] {
        &self.launch_args
    }

    pub fn tasks(&self) -> &[JumpTask] {
        &self.tasks
    }

    pub fn categories(&self) -> &[JumpCategory] {
        &self.categories
    }

    /// Whether the list has no task at all.
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty() && self.categories.iter().all(|c| c.tasks.is_empty())
    }

    /// The task with this id, loose or in a category.
    pub fn find_task(&self, id: &str) -> Option<&JumpTask> {
        self.tasks
            .iter()
            .chain(self.categories.iter().flat_map(|c| c.tasks.iter()))
            .find(|task| task.id == id)
    }

    /// The list without its [`JumpTask::running_only`] tasks, as it stays
    /// after the session ends.
    pub fn persistent(&self) -> Self {
        let keep = |tasks: &[JumpTask]| -> Vec<JumpTask> {
            tasks.iter().filter(|t| !t.running_only).cloned().collect()
        };
        Self {
            launch_args: self.launch_args.clone(),
            tasks: keep(&self.tasks),
            categories: self
                .categories
                .iter()
                .map(|c| JumpCategory {
                    title: c.title.clone(),
                    tasks: keep(&c.tasks),
                })
                .collect(),
        }
    }

    /// The program arguments of a task's shortcut: the launch arguments, then
    /// the id.
    pub fn arguments_for(&self, task: &JumpTask) -> Vec<String> {
        let mut args = self.launch_args.clone();
        args.push(task.id.clone());
        args
    }
}

/// Why the jump list is not showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JumpListError {
    /// This target has no jump list or dock menu.
    Unsupported,
    /// The system reported something else.
    Platform(String),
}

impl fmt::Display for JumpListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("jump lists are not supported on this target"),
            Self::Platform(why) => write!(f, "the jump list failed: {why}"),
        }
    }
}

impl std::error::Error for JumpListError {}

/// What a jump list backend reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JumpListEvent {
    /// The user chose the task with this id in a menu of the running app
    /// (macOS). On Windows chosen tasks arrive through the single instance
    /// channel instead.
    Task(String),
    /// The list could not be set.
    Failed(JumpListError),
}

/// The channel from a backend to the app. Backends hold it in an `Arc`.
pub(crate) struct Sink {
    on_event: Mutex<Box<dyn FnMut(JumpListEvent) + Send>>,
}

#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
impl Sink {
    fn emit(&self, event: JumpListEvent) {
        if let Ok(mut on_event) = self.on_event.lock() {
            on_event(event);
        }
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn task(&self, id: &str) {
        self.emit(JumpListEvent::Task(id.to_owned()));
    }

    pub(crate) fn failed(&self, error: JumpListError) {
        self.emit(JumpListEvent::Failed(error));
    }
}

/// A jump list handed to the system. Dropping it ends the session: macOS
/// drops the dock menu, Windows keeps the [`JumpList::persistent`] part.
pub struct JumpListSession {
    /// `None` for a list that never reaches the system ([`JumpListSession::inert`]).
    session: Option<imp::Session>,
}

impl JumpListSession {
    /// Whether this target has a jump list or dock menu backend.
    pub fn supported() -> bool {
        imp::SUPPORTED
    }

    /// Hands `list` to the system and returns at once.
    ///
    /// `on_event` receives tasks chosen in the running app's menu (macOS) or
    /// [`JumpListEvent::Failed`]. On a target without a backend it gets
    /// [`JumpListError::Unsupported`] before this call returns. On macOS the
    /// call, [`JumpListSession::update`] and the drop must happen on the main
    /// thread, and `on_event` runs there.
    pub fn show(list: &JumpList, on_event: impl FnMut(JumpListEvent) + Send + 'static) -> Self {
        let sink = Arc::new(Sink {
            on_event: Mutex::new(Box::new(on_event)),
        });
        Self {
            session: Some(imp::start(list, sink)),
        }
    }

    /// A session that shows nothing, for tests of code that keeps one.
    pub fn inert() -> Self {
        Self { session: None }
    }

    /// Replaces the list.
    pub fn update(&mut self, list: &JumpList) {
        if let Some(session) = &mut self.session {
            session.update(list);
        }
    }
}

impl fmt::Debug for JumpListSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JumpListSession").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> JumpList {
        JumpList::new()
            .launch_args(["--action"])
            .task(JumpTask::new("mute", "Mute microphone").running_only())
            .category(
                JumpCategory::new("Favourites")
                    .task(JumpTask::new("join:!a", "Lounge").description("Join the call")),
            )
    }

    #[test]
    fn tasks_are_found_loose_and_in_categories() {
        let list = list();
        assert_eq!(list.find_task("mute").unwrap().label(), "Mute microphone");
        assert_eq!(
            list.find_task("join:!a").unwrap().description_text(),
            "Join the call"
        );
        assert!(list.find_task("gone").is_none());
        assert_eq!(
            list.arguments_for(list.find_task("join:!a").unwrap()),
            vec!["--action".to_owned(), "join:!a".to_owned()]
        );
    }

    #[test]
    fn the_persistent_part_keeps_only_tasks_that_start_something() {
        let kept = list().persistent();
        assert!(kept.tasks().is_empty());
        assert_eq!(kept.categories()[0].tasks().len(), 1);
        assert_eq!(kept.launch_arguments(), ["--action"]);
        assert!(!kept.is_empty());
        assert!(JumpList::new().is_empty());
        assert!(JumpList::new()
            .category(JumpCategory::new("None"))
            .is_empty());
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[test]
    fn unsupported_targets_report_it_before_returning() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let _session = JumpListSession::show(&list(), {
            let seen = seen.clone();
            move |event| seen.lock().unwrap().push(event)
        });
        assert!(!JumpListSession::supported());
        assert_eq!(
            *seen.lock().unwrap(),
            vec![JumpListEvent::Failed(JumpListError::Unsupported)]
        );
    }
}
