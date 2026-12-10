//! The jump list or dock menu on the app, and the single instance channel
//! that brings a jump list task, or any later start, to the running app.
//!
//! Like the tray, the app keeps the [`JumpList`] it wants in a
//! [`JumpListController`] that any thread may change, and the native window
//! host hands a changed list to the system in its idle pass. Headless runs
//! and tests never touch the platform.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::platform::{InstanceServer, JumpList, JumpListError, JumpListEvent, JumpListSession};

type JumpListHandler = Box<dyn FnMut(JumpListEvent) + 'static>;
type InstanceHandler = Box<dyn FnMut(Vec<String>) + 'static>;

/// Hands out a new value for every change to any controller.
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

struct Shared {
    list: Mutex<Option<JumpList>>,
    /// Changes whenever the list does. 0 for a controller never set.
    revision: AtomicU64,
    wake: RedrawSignal,
}

/// The jump list an app wants, changeable from any thread. Cheap to clone;
/// every clone changes the same list. Get it with [`App::jump_list`].
#[derive(Clone)]
pub struct JumpListController(Arc<Shared>);

impl JumpListController {
    fn new(wake: RedrawSignal) -> Self {
        Self(Arc::new(Shared {
            list: Mutex::new(None),
            revision: AtomicU64::new(0),
            wake,
        }))
    }

    /// Hands `list` to the system, in place of the earlier one. Does nothing
    /// when it is the list already set.
    pub fn set(&self, list: JumpList) {
        let Ok(mut current) = self.0.list.lock() else {
            return;
        };
        if current.as_ref() == Some(&list) {
            return;
        }
        *current = Some(list);
        self.0.revision.store(
            NEXT_REVISION.fetch_add(1, Ordering::Relaxed),
            Ordering::Release,
        );
        drop(current);
        self.0.wake.request_redraw();
    }

    /// The list set now, if any.
    pub fn list(&self) -> Option<JumpList> {
        self.0.list.lock().ok().and_then(|list| list.clone())
    }

    fn revision(&self) -> u64 {
        self.0.revision.load(Ordering::Acquire)
    }
}

impl std::fmt::Debug for JumpListController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JumpListController")
            .field("list", &self.list())
            .finish()
    }
}

#[derive(Default)]
pub(crate) struct JumpListRegistry {
    controller: Option<JumpListController>,
    handler: Option<JumpListHandler>,
    synced: u64,
    session: Option<JumpListSession>,
    error: Option<JumpListError>,
    /// The single instance server, until the host starts listening.
    instance: Option<InstanceServer>,
    instance_handler: Option<InstanceHandler>,
}

impl JumpListRegistry {
    pub(crate) fn is_unused(&self) -> bool {
        self.controller.is_none()
            && self.handler.is_none()
            && self.instance.is_none()
            && self.instance_handler.is_none()
    }
}

impl App {
    /// Whether this target has a jump list (Windows) or dock menu (macOS).
    pub fn jump_list_supported() -> bool {
        JumpListSession::supported()
    }

    /// The controller of this app's jump list. Set a list on it to fill the
    /// menu of the taskbar button or dock icon; only the native window host
    /// passes it to the system.
    pub fn jump_list(&mut self) -> JumpListController {
        let wake = self.redraw_signal.clone();
        self.jump_list
            .controller
            .get_or_insert_with(|| JumpListController::new(wake))
            .clone()
    }

    /// Sets the handler for tasks chosen in the running app's dock menu
    /// (macOS) and for failures, replacing an earlier one. It runs on the UI
    /// thread. On Windows a chosen task starts the program again: it reaches
    /// the running app through [`App::serve_instance`].
    pub fn on_jump_list_event(&mut self, handler: impl FnMut(JumpListEvent) + 'static) {
        self.jump_list.handler = Some(Box::new(handler));
    }

    /// Runs the jump list handler with `event`, as the system would. A task
    /// that is not in the list is not passed on. Returns whether a handler
    /// ran.
    pub fn dispatch_jump_list_event(&mut self, event: JumpListEvent) -> bool {
        if let JumpListEvent::Task(id) = &event {
            let known = self
                .jump_list
                .controller
                .as_ref()
                .and_then(JumpListController::list)
                .is_some_and(|list| list.find_task(id).is_some());
            if !known {
                return false;
            }
        }
        if let JumpListEvent::Failed(error) = &event {
            self.jump_list.error = Some(error.clone());
        }
        match &mut self.jump_list.handler {
            Some(handler) => {
                handler(event);
                true
            }
            None => false,
        }
    }

    /// Why the jump list is not showing, once the system said so.
    pub fn jump_list_error(&self) -> Option<&JumpListError> {
        self.jump_list.error.as_ref()
    }

    /// Takes the messages of later starts of the program (see
    /// [`claim_instance`](crate::platform::claim_instance)): the native window
    /// host listens on `server` while it runs and calls `handler` with each
    /// message on the UI thread. A headless host does not listen.
    pub fn serve_instance(
        &mut self,
        server: InstanceServer,
        handler: impl FnMut(Vec<String>) + 'static,
    ) {
        self.jump_list.instance = Some(server);
        self.jump_list.instance_handler = Some(Box::new(handler));
    }

    /// Runs the instance handler with a message, as a later start would.
    /// Returns whether a handler ran.
    pub fn dispatch_instance_message(&mut self, message: Vec<String>) -> bool {
        match &mut self.jump_list.instance_handler {
            Some(handler) => {
                handler(message);
                true
            }
            None => false,
        }
    }

    /// The single instance server for the host to listen on, once.
    pub(crate) fn take_instance_server(&mut self) -> Option<InstanceServer> {
        self.jump_list.instance.take()
    }

    /// Whether the list changed since the host last gave it to the system.
    pub(crate) fn jump_list_stale(&self) -> bool {
        self.jump_list
            .controller
            .as_ref()
            .is_some_and(|c| c.revision() != self.jump_list.synced)
    }

    /// Hands the current list to the system. `show` starts a new session.
    pub(crate) fn sync_jump_list_session(
        &mut self,
        show: impl FnOnce(&JumpList) -> JumpListSession,
    ) {
        let Some(controller) = self.jump_list.controller.clone() else {
            return;
        };
        let registry = &mut self.jump_list;
        registry.synced = controller.revision();
        let Some(list) = controller.list() else {
            return;
        };
        match registry.session.as_mut() {
            Some(session) => session.update(&list),
            None => {
                registry.error = None;
                registry.session = Some(show(&list));
            }
        }
    }

    /// Moves the controller, handlers, session and instance server into a
    /// rebuilt app.
    pub(crate) fn inherit_jump_list(&mut self, previous: &mut App) {
        self.jump_list = std::mem::take(&mut previous.jump_list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::JumpTask;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn list(label: &str) -> JumpList {
        JumpList::new()
            .launch_args(["--action"])
            .task(JumpTask::new("mute", label))
    }

    #[test]
    fn an_equal_list_is_no_change_and_a_shown_one_is_updated() {
        let mut app = App::new(64, 64);
        assert!(!app.jump_list_stale());
        let jump = app.jump_list();
        jump.set(list("Mute"));
        assert!(app.jump_list_stale());
        let mut shown = 0;
        app.sync_jump_list_session(|_| {
            shown += 1;
            JumpListSession::inert()
        });
        assert_eq!(shown, 1);
        jump.set(list("Mute"));
        assert!(!app.jump_list_stale());
        jump.set(list("Unmute"));
        assert!(app.jump_list_stale());
        app.sync_jump_list_session(|_| panic!("a shown list is updated"));
        assert!(!app.jump_list_stale());
    }

    #[test]
    fn dispatch_passes_known_tasks_and_keeps_failures() {
        let mut app = App::new(64, 64);
        app.jump_list().set(list("Mute"));
        let seen = Rc::new(RefCell::new(Vec::new()));
        app.on_jump_list_event({
            let seen = seen.clone();
            move |event| seen.borrow_mut().push(event)
        });
        assert!(app.dispatch_jump_list_event(JumpListEvent::Task("mute".into())));
        assert!(!app.dispatch_jump_list_event(JumpListEvent::Task("gone".into())));
        let failed = JumpListEvent::Failed(JumpListError::Unsupported);
        assert!(app.dispatch_jump_list_event(failed.clone()));
        assert_eq!(app.jump_list_error(), Some(&JumpListError::Unsupported));
        assert_eq!(
            *seen.borrow(),
            vec![JumpListEvent::Task("mute".into()), failed]
        );
    }

    #[test]
    fn instance_messages_reach_the_handler_and_survive_a_rebuild() {
        let mut old = App::new(64, 64);
        assert!(!old.dispatch_instance_message(vec![]));
        let seen = Rc::new(RefCell::new(Vec::new()));
        old.jump_list.instance_handler = Some(Box::new({
            let seen = seen.clone();
            move |message| seen.borrow_mut().push(message)
        }));
        let mut new = App::new(64, 64);
        new.inherit_jump_list(&mut old);
        assert!(old.jump_list.is_unused());
        assert!(new.dispatch_instance_message(vec!["--action".into(), "mute".into()]));
        assert_eq!(seen.borrow().len(), 1);
    }
}
