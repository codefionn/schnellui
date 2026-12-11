//! Files dragged in from the file manager.
//!
//! The native window host collects the files winit reports during one turn of
//! the event loop and hands them over as a single [`FileDropEvent`]. Each
//! window has its own [`App`], so each has its own handler. The handler is
//! app-wide: this module has no per-widget drop targets, because the widget
//! event plumbing only carries in-app drags, and the handler can hit-test the
//! reported position itself with [`App::hit_test`].

use std::path::PathBuf;

use super::*;

type FileDropHandler = Box<dyn FnMut(&FileDropEvent) -> bool + 'static>;

/// What the system reports while files are dragged over a window.
#[derive(Debug, Clone, PartialEq)]
pub enum FileDropEvent {
    /// Files are being dragged over the window and have not been released.
    Hovered {
        paths: Vec<PathBuf>,
        /// The last pointer position the window saw, in logical px. `None`
        /// when it saw none, which is common while the drag has not entered.
        position: Option<Point>,
    },
    /// The files were released over the window.
    Dropped {
        paths: Vec<PathBuf>,
        position: Option<Point>,
    },
    /// The drag left the window without a drop.
    Cancelled,
}

#[derive(Default)]
pub(crate) struct FileDropRegistry {
    handler: Option<FileDropHandler>,
}

impl FileDropRegistry {
    /// Takes `previous`'s handler when this one has none, so a remount that
    /// builds a fresh App keeps receiving drops.
    pub(crate) fn inherit(&mut self, previous: &mut FileDropRegistry) {
        if self.handler.is_none() {
            self.handler = previous.handler.take();
        }
    }
}

impl App {
    /// Sets the handler for files dragged onto this window, replacing an
    /// earlier one. It runs on the UI thread. Return `true` when the app
    /// accepted the event; the host then rebuilds the view if the handler
    /// changed state. Hovering and cancelling are reported too, so an app can
    /// show a drop hint.
    ///
    /// ```
    /// # use schnellui::{App, FileDropEvent};
    /// let mut app = App::new(320, 240);
    /// app.on_file_drop(|event| match event {
    ///     FileDropEvent::Dropped { paths, .. } => !paths.is_empty(),
    ///     _ => false,
    /// });
    /// ```
    pub fn on_file_drop(&mut self, handler: impl FnMut(&FileDropEvent) -> bool + 'static) {
        self.file_drop.handler = Some(Box::new(handler));
    }

    /// Runs the file drop handler with `event`, as the system would. Returns
    /// what the handler returned, or `false` when there is none. Tests and
    /// the debug server use this.
    pub fn dispatch_file_drop(&mut self, event: FileDropEvent) -> bool {
        match &mut self.file_drop.handler {
            Some(handler) => handler(&event),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn dispatch_reports_what_the_handler_accepted() {
        let mut app = App::new(64, 64);
        let event = FileDropEvent::Dropped {
            paths: vec!["/a.txt".into()],
            position: None,
        };
        assert!(!app.dispatch_file_drop(event.clone()));
        let seen = Rc::new(RefCell::new(Vec::new()));
        app.on_file_drop({
            let seen = seen.clone();
            move |event| {
                seen.borrow_mut().push(event.clone());
                matches!(event, FileDropEvent::Dropped { .. })
            }
        });
        assert!(app.dispatch_file_drop(event.clone()));
        assert!(!app.dispatch_file_drop(FileDropEvent::Cancelled));
        assert_eq!(*seen.borrow(), vec![event, FileDropEvent::Cancelled]);
    }
}
