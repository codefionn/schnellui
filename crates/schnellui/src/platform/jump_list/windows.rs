//! The jump list of the taskbar button and Start entry, set through
//! `ICustomDestinationList`.
//!
//! Each list is built anew and committed whole: `BeginList`, one
//! `AppendCategory` per category, `AddUserTasks` for the loose tasks, then
//! `CommitList`. An empty list deletes the system's instead. Every task is a
//! shell link to this program with the list's launch arguments and the task's
//! id, so choosing it starts the program again (see the module docs of
//! [`super`]).
//!
//! COM objects belong to the apartment that made them, so all COM work runs
//! on one thread of its own. [`start`] and [`Session::update`] only store the
//! newest list for it and wake it; a list that was never built because a
//! newer one came first is skipped.
//!
//! The list goes to the process's AppUserModelID: the explicit one when the
//! app set it with `SetCurrentProcessExplicitAppUserModelID` before its first
//! window, otherwise the one Windows derives from the program's path. That is
//! the id the taskbar button has, so the list shows on it.
//!
//! Users can remove items of a category from the list. Adding one of those
//! again fails the whole `AppendCategory` with `E_ACCESSDENIED`, so items
//! whose arguments match a removed one are left out. Loose tasks cannot be
//! removed.

use std::mem::ManuallyDrop;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use windows::core::{Interface, HSTRING};
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, SHStrDupW,
    ShellLink,
};

use super::{JumpList, JumpListError, JumpTask, Sink};

pub(super) const SUPPORTED: bool = true;

/// How long dropping a session waits for the list without the running-only
/// tasks to be committed.
const FAREWELL: Duration = Duration::from_secs(2);

/// Room for the arguments of a removed item. Longer ones are cut and match
/// nothing.
const ARGUMENTS_UNITS: usize = 4096;

/// What the session hands the jump list thread.
#[derive(Default)]
struct Pending {
    /// The newest list not yet built.
    list: Option<JumpList>,
    /// The session was dropped: build what is pending, then end.
    stop: bool,
}

struct Shared {
    pending: Mutex<Pending>,
    wake: Condvar,
}

impl Shared {
    fn send(&self, list: Option<JumpList>, stop: bool) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if list.is_some() {
            pending.list = list;
        }
        pending.stop |= stop;
        self.wake.notify_one();
    }

    /// Waits for the next list. `None` once the session is gone and every
    /// list is built.
    fn next(&self) -> Option<JumpList> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(list) = pending.list.take() {
                return Some(list);
            }
            if pending.stop {
                return None;
            }
            pending = self
                .wake
                .wait(pending)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

pub(super) struct Session {
    shared: Arc<Shared>,
    /// The list the app asked for last, to work out what stays after the drop.
    latest: JumpList,
    /// Disconnects when the thread ends. `None` when it never started.
    finished: Option<mpsc::Receiver<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Session {
    pub(super) fn update(&mut self, list: &JumpList) {
        self.latest.clone_from(list);
        self.shared.send(Some(list.clone()), false);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Windows keeps the list after the program ends, so the tasks that
        // only work while it runs must go now.
        let persistent = self.latest.persistent();
        let changed = persistent != self.latest;
        self.shared.send(changed.then_some(persistent), true);
        let Some(finished) = self.finished.take() else {
            return;
        };
        // The thread never sends; its end drops the sender. A thread still
        // busy after the wait is left to finish on its own.
        if let Err(RecvTimeoutError::Disconnected) = finished.recv_timeout(FAREWELL) {
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

pub(super) fn start(list: &JumpList, sink: Arc<Sink>) -> Session {
    let shared = Arc::new(Shared {
        pending: Mutex::new(Pending {
            list: Some(list.clone()),
            stop: false,
        }),
        wake: Condvar::new(),
    });
    let (done, finished) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name("schnellui-jump-list".into())
        .spawn({
            let shared = shared.clone();
            let sink = sink.clone();
            move || {
                run(&shared, &sink);
                drop(done);
            }
        });
    let (finished, thread) = match spawned {
        Ok(thread) => (Some(finished), Some(thread)),
        Err(error) => {
            sink.failed(JumpListError::Platform(error.to_string()));
            (None, None)
        }
    };
    Session {
        shared,
        latest: list.clone(),
        finished,
        thread,
    }
}

fn run(shared: &Shared, sink: &Sink) {
    // SAFETY: called once on this thread before any COM use, and balanced by
    // `CoUninitialize` below after every COM object is released.
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if let Err(error) = init.ok() {
        sink.failed(JumpListError::Platform(format!("CoInitializeEx: {error}")));
        return;
    }
    while let Some(list) = shared.next() {
        if let Err(why) = apply(&list) {
            sink.failed(JumpListError::Platform(why));
        }
    }
    // SAFETY: matches the successful `CoInitializeEx` above; `apply` released
    // its objects when it returned.
    unsafe { CoUninitialize() };
}

/// Names the failed call in an error.
fn failed(what: &'static str) -> impl FnOnce(windows::core::Error) -> String {
    move |error| format!("{what}: {error}")
}

/// Replaces the system's jump list with `list`.
fn apply(list: &JumpList) -> Result<(), String> {
    // SAFETY: COM is initialized on this thread; every call below gets live
    // interfaces and 0-terminated strings that outlive it.
    unsafe {
        let destinations: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)
                .map_err(failed("CoCreateInstance(DestinationList)"))?;
        if list.is_empty() {
            return destinations
                .DeleteList(None)
                .map_err(failed("ICustomDestinationList::DeleteList"));
        }
        let mut slots = 0u32;
        let removed: IObjectArray = destinations
            .BeginList(&mut slots)
            .map_err(failed("ICustomDestinationList::BeginList"))?;
        let removed = removed_arguments(&removed);
        let built = fill(&destinations, list, &removed).and_then(|()| {
            destinations
                .CommitList()
                .map_err(failed("ICustomDestinationList::CommitList"))
        });
        if built.is_err() {
            let _ = destinations.AbortList();
        }
        built
    }
}

/// Adds the categories and the loose tasks to a list begun with `BeginList`.
fn fill(
    destinations: &ICustomDestinationList,
    list: &JumpList,
    removed: &[String],
) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("the program's path is unknown: {error}"))?;
    let exe = HSTRING::from(exe.as_os_str());
    for category in list.categories() {
        let tasks: Vec<(&JumpTask, String)> = category
            .tasks()
            .iter()
            .map(|task| (task, command_line(&list.arguments_for(task))))
            .filter(|(_, arguments)| !removed.contains(arguments))
            .collect();
        if tasks.is_empty() {
            continue;
        }
        let links = collection(&exe, &tasks)?;
        // SAFETY: COM is initialized on this thread and the list is begun.
        unsafe { destinations.AppendCategory(&HSTRING::from(category.title()), &links) }
            .map_err(failed("ICustomDestinationList::AppendCategory"))?;
    }
    if !list.tasks().is_empty() {
        let tasks: Vec<(&JumpTask, String)> = list
            .tasks()
            .iter()
            .map(|task| (task, command_line(&list.arguments_for(task))))
            .collect();
        let links = collection(&exe, &tasks)?;
        // SAFETY: as above.
        unsafe { destinations.AddUserTasks(&links) }
            .map_err(failed("ICustomDestinationList::AddUserTasks"))?;
    }
    Ok(())
}

/// A collection of shell links, one per task with its command line.
fn collection(exe: &HSTRING, tasks: &[(&JumpTask, String)]) -> Result<IObjectArray, String> {
    // SAFETY: COM is initialized on this thread.
    let collection: IObjectCollection =
        unsafe { CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER) }
            .map_err(failed("CoCreateInstance(EnumerableObjectCollection)"))?;
    for (task, arguments) in tasks {
        let link = shell_link(exe, task, arguments)?;
        // SAFETY: both objects are live.
        unsafe { collection.AddObject(&link) }.map_err(failed("IObjectCollection::AddObject"))?;
    }
    collection
        .cast()
        .map_err(failed("IObjectCollection as IObjectArray"))
}

/// A link that starts this program with `arguments`, titled with the
/// task's label.
fn shell_link(exe: &HSTRING, task: &JumpTask, arguments: &str) -> Result<IShellLinkW, String> {
    let description = if task.description_text().is_empty() {
        task.label()
    } else {
        task.description_text()
    };
    // SAFETY: COM is initialized on this thread; the strings outlive each
    // call. The title variant owns a `CoTaskMemAlloc` copy of the label,
    // the allocator COM frees a `VT_LPWSTR` with, and `PropVariantClear`
    // frees it once the store has taken its own copy. A variant pointing at
    // Rust-owned memory corrupts the heap in `Commit`.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(failed("CoCreateInstance(ShellLink)"))?;
        link.SetPath(exe).map_err(failed("IShellLinkW::SetPath"))?;
        link.SetArguments(&HSTRING::from(arguments))
            .map_err(failed("IShellLinkW::SetArguments"))?;
        link.SetDescription(&HSTRING::from(description))
            .map_err(failed("IShellLinkW::SetDescription"))?;
        link.SetIconLocation(exe, 0)
            .map_err(failed("IShellLinkW::SetIconLocation"))?;
        let store: IPropertyStore = link
            .cast()
            .map_err(failed("IShellLinkW as IPropertyStore"))?;
        let title = SHStrDupW(&HSTRING::from(task.label())).map_err(failed("SHStrDupW"))?;
        let mut value = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_LPWSTR,
                    Anonymous: PROPVARIANT_0_0_0 { pwszVal: title },
                    ..Default::default()
                }),
            },
        };
        let set = store.SetValue(&PKEY_Title, &value);
        let _ = PropVariantClear(&mut value);
        set.map_err(failed("IPropertyStore::SetValue(PKEY_Title)"))?;
        store.Commit().map_err(failed("IPropertyStore::Commit"))?;
        Ok(link)
    }
}

/// The arguments of the links the user removed from the list. Items that
/// are not links, or whose arguments cannot be read, are skipped.
fn removed_arguments(removed: &IObjectArray) -> Vec<String> {
    // SAFETY: COM is initialized on this thread; `buffer` is writable for
    // its whole length, and `GetArguments` 0-terminates what it writes.
    unsafe {
        let count = removed.GetCount().unwrap_or(0);
        let mut buffer = vec![0u16; ARGUMENTS_UNITS];
        (0..count)
            .filter_map(|index| {
                let link: IShellLinkW = removed.GetAt(index).ok()?;
                buffer.fill(0);
                link.GetArguments(&mut buffer).ok()?;
                let end = buffer.iter().position(|&unit| unit == 0)?;
                String::from_utf16(&buffer[..end]).ok()
            })
            .collect()
    }
}

/// The arguments as one command line that `CommandLineToArgvW`, and so
/// Rust's `std::env::args`, splits back into the same list.
fn command_line(arguments: &[String]) -> String {
    let mut line = String::new();
    for (index, argument) in arguments.iter().enumerate() {
        if index > 0 {
            line.push(' ');
        }
        quote_into(&mut line, argument);
    }
    line
}

/// Appends one argument. One without space, tab or quote goes as it is;
/// any other is quoted. Inside quotes, backslashes stand for themselves
/// except before a quote, so the ones before a quote, and those at the end
/// before the closing quote, are doubled, and a quote gets one more
/// backslash.
fn quote_into(line: &mut String, argument: &str) {
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) {
        line.push_str(argument);
        return;
    }
    line.push('"');
    let mut backslashes = 0;
    for ch in argument.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                line.push('"');
                backslashes = 0;
            }
            _ => {
                line.extend(std::iter::repeat_n('\\', backslashes));
                line.push(ch);
                backslashes = 0;
            }
        }
    }
    line.extend(std::iter::repeat_n('\\', backslashes * 2));
    line.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(arguments: &[&str]) -> String {
        command_line(&arguments.iter().map(|&a| a.to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn plain_arguments_go_as_they_are() {
        assert_eq!(line(&["--action", "join:!a:host"]), "--action join:!a:host");
        assert_eq!(line(&[r"C:\dir\file"]), r"C:\dir\file");
        assert_eq!(line(&[]), "");
    }

    #[test]
    fn empty_and_spaced_arguments_are_quoted() {
        assert_eq!(
            line(&["", "a b", "tab\there"]),
            "\"\" \"a b\" \"tab\there\""
        );
    }

    #[test]
    fn quotes_and_the_backslashes_before_them_are_escaped() {
        assert_eq!(line(&[r#"say "hi""#]), r#""say \"hi\"""#);
        assert_eq!(line(&[r#"a\"b"#]), r#""a\\\"b""#);
        assert_eq!(line(&[r"a\b c"]), r#""a\b c""#);
    }

    #[test]
    fn trailing_backslashes_in_quotes_are_doubled() {
        assert_eq!(line(&[r"C:\my dir\"]), r#""C:\my dir\\""#);
        assert_eq!(line(&[r"C:\dir\"]), r"C:\dir\");
    }
}
