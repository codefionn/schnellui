//! AppKit backend: the dock menu.
//!
//! AppKit asks the application delegate for the dock menu each time the user
//! opens it, through `applicationDockMenu:`. winit owns the delegate (its
//! `WinitApplicationDelegate` class) and does not answer that message, so the
//! first [`start`] adds the method to the delegate's class at runtime. The
//! added method builds a fresh `NSMenu` from the list the newest session
//! keeps in a main-thread `thread_local`, or returns nil when no session is
//! live, so the dock shows only its own entries. The method is added once per
//! process; later sessions only swap the `thread_local` content.
//!
//! One Objective-C class, `SchnellUiDockMenuTarget`, is the target of every
//! task item. It has one action selector and finds the task's id through the
//! item's tag.
//!
//! Everything runs on the main thread, which is where the window host runs.
//! This file is type-checked from other hosts but has not run on a Mac.

use std::cell::{Cell, RefCell};
use std::ptr;
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly, Message};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
use objc2_foundation::{MainThreadMarker, NSInteger, NSObject, NSObjectProtocol, NSString};

use super::{JumpList, JumpListError, JumpTask, Sink};

pub(super) const SUPPORTED: bool = true;

struct TargetIvars {
    sink: Arc<Sink>,
    /// The id of each task item of the newest menu, indexed by the item's tag.
    ids: RefCell<Vec<String>>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements, and the class does
    // not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SchnellUiDockMenuTarget"]
    #[ivars = TargetIvars]
    struct DockTarget;

    // SAFETY: `NSObjectProtocol` has no safety requirements.
    unsafe impl NSObjectProtocol for DockTarget {}

    impl DockTarget {
        // SAFETY: the signature matches the `-(void)action:(id)sender` shape
        // AppKit calls; the sender is always the `NSMenuItem` that was chosen.
        #[unsafe(method(schnellUiDockItemChosen:))]
        fn chosen(&self, sender: &NSMenuItem) {
            // The callback may end the session, which releases this target.
            // Hold it until the method returns.
            let _alive = self.retain();
            let ivars = self.ivars();
            // Copy the id out so the callback may update the list.
            let id = usize::try_from(sender.tag())
                .ok()
                .and_then(|index| ivars.ids.borrow().get(index).cloned());
            if let Some(id) = id {
                ivars.sink.task(&id);
            }
        }
    }
);

impl DockTarget {
    fn new(mtm: MainThreadMarker, sink: Arc<Sink>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(TargetIvars {
            sink,
            ids: RefCell::new(Vec::new()),
        });
        // SAFETY: `NSObject`'s `init` has the signature `-(instancetype)init`.
        unsafe { msg_send![super(this), init] }
    }
}

/// What the dock menu shows, set by the newest session.
struct Dock {
    /// The session that set it, so an older session's drop leaves it alone.
    owner: u64,
    list: JumpList,
    /// Kept here because menu items reference their target only weakly.
    target: Retained<DockTarget>,
}

thread_local! {
    static DOCK: RefCell<Option<Dock>> = const { RefCell::new(None) };
    /// Whether `applicationDockMenu:` was added to the delegate's class.
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    static NEXT_OWNER: Cell<u64> = const { Cell::new(0) };
}

/// The live dock menu. `owner` is `None` when it could not be shown.
pub(super) struct Session {
    owner: Option<u64>,
}

fn menu_item(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    // SAFETY: no action selector is given, so there is nothing to validate.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc::<NSMenuItem>(),
            &NSString::from_str(title),
            None,
            &NSString::from_str(""),
        )
    }
}

/// Adds an item for `task` to `menu`. Its tag is the index of its id in the
/// target's list.
fn add_task(mtm: MainThreadMarker, menu: &NSMenu, target: &DockTarget, task: &JumpTask) {
    let item = menu_item(mtm, task.label());
    let tag = {
        let mut ids = target.ivars().ids.borrow_mut();
        ids.push(task.id().to_owned());
        ids.len() - 1
    };
    // A menu cannot hold anywhere near `NSInteger::MAX` items.
    item.setTag(NSInteger::try_from(tag).unwrap_or(NSInteger::MAX));
    // SAFETY: the selector is the target class's one action, and the
    // `thread_local` keeps the target alive while the session lives.
    unsafe {
        item.setTarget(Some(target));
        item.setAction(Some(sel!(schnellUiDockItemChosen:)));
    }
    item.setEnabled(true);
    if !task.description_text().is_empty() {
        item.setToolTip(Some(&NSString::from_str(task.description_text())));
    }
    menu.addItem(&item);
}

/// An `NSMenu` of `list`: loose tasks first, then each category that has
/// tasks under a disabled title item, set apart by a separator.
fn ns_menu(mtm: MainThreadMarker, target: &DockTarget, list: &JumpList) -> Retained<NSMenu> {
    // The previous menu is gone once AppKit asks again, so its tags may be
    // reused.
    target.ivars().ids.borrow_mut().clear();
    let menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str(""));
    // The title items stay disabled; without this AppKit would enable every
    // item and ignore ours.
    menu.setAutoenablesItems(false);
    for task in list.tasks() {
        add_task(mtm, &menu, target, task);
    }
    for category in list.categories() {
        if category.tasks().is_empty() {
            continue;
        }
        if menu.numberOfItems() > 0 {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        let title = menu_item(mtm, category.title());
        title.setEnabled(false);
        menu.addItem(&title);
        for task in category.tasks() {
            add_task(mtm, &menu, target, task);
        }
    }
    menu
}

/// The `applicationDockMenu:` method added to the delegate's class. Returns
/// an autoreleased menu, or nil when no session is live or the list is empty.
unsafe extern "C-unwind" fn dock_menu(
    _this: &AnyObject,
    _cmd: Sel,
    _sender: Option<&AnyObject>,
) -> *mut NSMenu {
    let Some(mtm) = MainThreadMarker::new() else {
        return ptr::null_mut();
    };
    DOCK.with_borrow(|dock| match dock {
        Some(dock) if !dock.list.is_empty() => {
            Retained::autorelease_return(ns_menu(mtm, &dock.target, &dock.list))
        }
        _ => ptr::null_mut(),
    })
}

/// Adds `applicationDockMenu:` to the class of the application's delegate,
/// once per process.
fn install(mtm: MainThreadMarker) -> Result<(), JumpListError> {
    if INSTALLED.get() {
        return Ok(());
    }
    let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else {
        return Err(JumpListError::Platform(
            "the application has no delegate to ask for the dock menu".into(),
        ));
    };
    let object: &AnyObject = delegate.as_ref();
    let class: &AnyClass = object.class();
    let selector = sel!(applicationDockMenu:);
    if class.responds_to(selector) {
        return Err(JumpListError::Platform(format!(
            "the application delegate ({class}) already makes its own dock menu"
        )));
    }
    let method: unsafe extern "C-unwind" fn(&AnyObject, Sel, Option<&AnyObject>) -> *mut NSMenu =
        dock_menu;
    // SAFETY: `Imp` is an untyped function pointer of the same size; the
    // runtime calls it with the argument and return types `@@:@` names,
    // which match `dock_menu`'s parameters.
    let imp = unsafe {
        std::mem::transmute::<
            unsafe extern "C-unwind" fn(&AnyObject, Sel, Option<&AnyObject>) -> *mut NSMenu,
            Imp,
        >(method)
    };
    // SAFETY: `class` is a registered class, the selector is valid and the
    // type string is NUL-terminated and describes `imp`.
    let added = unsafe {
        objc2::ffi::class_addMethod(
            ptr::from_ref(class).cast_mut(),
            selector,
            imp,
            c"@@:@".as_ptr(),
        )
    };
    if !added.as_bool() {
        return Err(JumpListError::Platform(format!(
            "could not add applicationDockMenu: to {class}"
        )));
    }
    INSTALLED.set(true);
    Ok(())
}

pub(super) fn start(list: &JumpList, sink: Arc<Sink>) -> Session {
    let Some(mtm) = MainThreadMarker::new() else {
        sink.failed(JumpListError::Platform(
            "the dock menu must be shown from the main thread".into(),
        ));
        return Session { owner: None };
    };
    if let Err(error) = install(mtm) {
        sink.failed(error);
        return Session { owner: None };
    }
    let owner = NEXT_OWNER.get();
    NEXT_OWNER.set(owner + 1);
    let dock = Dock {
        owner,
        list: list.clone(),
        target: DockTarget::new(mtm, sink),
    };
    // The previous session's content drops here; that session's own drop then
    // finds a different owner and leaves this one in place.
    DOCK.replace(Some(dock));
    Session { owner: Some(owner) }
}

impl Session {
    /// Replaces the list the dock menu is built from. AppKit asks for the
    /// menu when the user opens it, so nothing else needs to happen.
    pub(super) fn update(&mut self, list: &JumpList) {
        let Some(owner) = self.owner else {
            return;
        };
        if MainThreadMarker::new().is_none() {
            return;
        }
        DOCK.with_borrow_mut(|dock| {
            if let Some(dock) = dock.as_mut().filter(|dock| dock.owner == owner) {
                dock.list = list.clone();
            }
        });
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let Some(owner) = self.owner else {
            return;
        };
        // Off the main thread this reaches another thread's empty slot, and
        // the main thread's content stays; the session docs ask for the main
        // thread.
        if MainThreadMarker::new().is_none() {
            return;
        }
        let gone = DOCK.with_borrow_mut(|dock| {
            if dock.as_ref().is_some_and(|dock| dock.owner == owner) {
                dock.take()
            } else {
                None
            }
        });
        // Released outside the borrow, in case releasing the target runs code
        // that opens the dock menu again.
        drop(gone);
    }
}
