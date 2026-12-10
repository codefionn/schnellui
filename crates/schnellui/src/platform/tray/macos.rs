//! AppKit backend: an `NSStatusItem` in the menu bar with an `NSMenu`.
//!
//! Everything runs on the main thread, which is where the window host runs.
//! [`start`] asks the system status bar for a status item of variable width,
//! puts the picture on its button and attaches the menu. One Objective-C
//! class, `SchnellUiTrayTarget`, is the target of every menu entry. It has one
//! action selector and finds the entry's action id through the item's tag.
//!
//! A status item with a menu opens that menu on any click, so this backend
//! never sends [`TrayEvent::Activated`](super::TrayEvent::Activated). Apps put
//! a "Show window" entry in the menu instead.
//!
//! The picture is copied into an `NSBitmapImageRep` that AppKit allocates,
//! as straight RGBA, and shown 18 points high, the usual menu bar icon size.
//! It is not a template image: AppKit shows its colors as they are and does
//! not tint it for dark menu bars.
//!
//! This file is type-checked from other hosts but has not run on a Mac.

use std::cell::RefCell;
use std::ptr;
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::{define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSBitmapFormat, NSBitmapImageRep, NSDeviceRGBColorSpace, NSImage, NSMenu, NSMenuItem,
    NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{MainThreadMarker, NSInteger, NSObject, NSObjectProtocol, NSSize, NSString};

use super::{Sink, TrayError, TrayIcon, TrayImage, TrayItem};

pub(super) const SUPPORTED: bool = true;

/// The height of the picture in the menu bar, in points.
const ICON_POINTS: f64 = 18.0;

struct TargetIvars {
    sink: Arc<Sink>,
    /// The action id of each menu entry, indexed by the entry's tag.
    actions: RefCell<Vec<String>>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements, and the class does
    // not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SchnellUiTrayTarget"]
    #[ivars = TargetIvars]
    struct TrayTarget;

    // SAFETY: `NSObjectProtocol` has no safety requirements.
    unsafe impl NSObjectProtocol for TrayTarget {}

    impl TrayTarget {
        // SAFETY: the signature matches the `-(void)action:(id)sender` shape
        // AppKit calls; the sender is always the `NSMenuItem` that was chosen.
        #[unsafe(method(schnellUiTrayItemChosen:))]
        fn chosen(&self, sender: &NSMenuItem) {
            let ivars = self.ivars();
            // Copy the id out so the callback may update the tray, which
            // rebuilds the list.
            let id = usize::try_from(sender.tag())
                .ok()
                .and_then(|index| ivars.actions.borrow().get(index).cloned());
            if let Some(id) = id {
                ivars.sink.item(&id);
            }
        }
    }
);

impl TrayTarget {
    fn new(mtm: MainThreadMarker, sink: Arc<Sink>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(TargetIvars {
            sink,
            actions: RefCell::new(Vec::new()),
        });
        // SAFETY: `NSObject`'s `init` has the signature `-(instancetype)init`.
        unsafe { msg_send![super(this), init] }
    }

    fn sink(&self) -> &Sink {
        &self.ivars().sink
    }
}

/// The status item on screen. Holds the target alive, since menu items only
/// reference their target weakly.
struct Shown {
    item: Retained<NSStatusItem>,
    target: Retained<TrayTarget>,
}

/// The live tray icon. Empty when it could not be shown.
pub(super) struct Session {
    shown: Option<Shown>,
}

/// An `NSImage` of `image`, `ICON_POINTS` high and as wide as its aspect
/// ratio asks. `None` when AppKit cannot make the bitmap.
fn ns_image(image: &TrayImage) -> Option<Retained<NSImage>> {
    let width = usize::try_from(image.width()).ok()?;
    let height = usize::try_from(image.height()).ok()?;
    let row = width * 4;
    // SAFETY: `planes` is null, so AppKit allocates and owns the pixel
    // buffer. The color space name is an AppKit constant. The numbers
    // describe one plane of 8-bit RGBA with straight alpha, `row` bytes per
    // line; `TrayImage` keeps both sides within 1..=1024.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            ptr::null_mut(),
            NSInteger::try_from(width).ok()?,
            NSInteger::try_from(height).ok()?,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            NSBitmapFormat::AlphaNonpremultiplied,
            NSInteger::try_from(row).ok()?,
            32,
        )
    }?;
    let data = rep.bitmapData();
    let stride = usize::try_from(rep.bytesPerRow()).ok()?;
    if data.is_null() || stride < row {
        return None;
    }
    for (y, line) in image.rgba().chunks_exact(row).take(height).enumerate() {
        // SAFETY: AppKit allocated `stride * height` bytes at `data` for this
        // rep, `y` is below `height` and `line` is `row <= stride` bytes. The
        // source is a Rust slice, so the two cannot overlap.
        unsafe { ptr::copy_nonoverlapping(line.as_ptr(), data.add(y * stride), row) };
    }
    let points = NSSize::new(
        ICON_POINTS * image.width() as f64 / image.height() as f64,
        ICON_POINTS,
    );
    // The rep's size in points sets its density: a 36 or 64 pixel picture
    // stays sharp on a Retina screen.
    rep.setSize(points);
    let ns_image = NSImage::initWithSize(NSImage::alloc(), points);
    ns_image.addRepresentation(&rep);
    Some(ns_image)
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

/// An `NSMenu` of `items`. Each action gets the next tag, and its id goes
/// into the target's list at that index.
fn ns_menu(mtm: MainThreadMarker, target: &TrayTarget, items: &[TrayItem]) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str(""));
    // Items carry their own enabled flag; without this AppKit would enable
    // every item whose target responds and ignore ours.
    menu.setAutoenablesItems(false);
    for entry in items {
        let item = match entry {
            TrayItem::Action(action) => {
                let item = menu_item(mtm, action.label());
                let tag = {
                    let mut actions = target.ivars().actions.borrow_mut();
                    actions.push(action.id().to_owned());
                    actions.len() - 1
                };
                // A menu cannot hold anywhere near `NSInteger::MAX` items.
                item.setTag(NSInteger::try_from(tag).unwrap_or(NSInteger::MAX));
                // SAFETY: the selector is the target class's one action, and
                // the session keeps the target alive as long as the menu.
                unsafe {
                    item.setTarget(Some(target));
                    item.setAction(Some(sel!(schnellUiTrayItemChosen:)));
                }
                item.setEnabled(action.is_enabled());
                // `NSControlStateValueOn` is 1 and `Off` is 0.
                item.setState(NSInteger::from(action.checked_state() == Some(true)));
                item
            }
            TrayItem::Separator => NSMenuItem::separatorItem(mtm),
            TrayItem::Submenu { label, items } => {
                let item = menu_item(mtm, label);
                item.setSubmenu(Some(&ns_menu(mtm, target, items)));
                item
            }
        };
        menu.addItem(&item);
    }
    menu
}

/// Puts the picture, tooltip and menu of `icon` on the status item.
fn apply(mtm: MainThreadMarker, shown: &Shown, icon: &TrayIcon) {
    let Shown { item, target } = shown;
    // The old menu goes away with this call, so its tags may be reused.
    target.ivars().actions.borrow_mut().clear();
    item.setMenu(Some(&ns_menu(mtm, target, icon.items())));

    let Some(button) = item.button(mtm) else {
        target
            .sink()
            .failed(TrayError::Platform("the status item has no button".into()));
        return;
    };
    let tooltip =
        (!icon.tooltip_text().is_empty()).then(|| NSString::from_str(icon.tooltip_text()));
    match ns_image(icon.image()) {
        Some(image) => {
            // VoiceOver reads the image description for an image-only button.
            image.setAccessibilityDescription(tooltip.as_deref());
            button.setImage(Some(&image));
        }
        None => target.sink().failed(TrayError::Platform(
            "AppKit could not make the tray picture".into(),
        )),
    }
    button.setToolTip(tooltip.as_deref());
}

pub(super) fn start(icon: &TrayIcon, sink: Arc<Sink>) -> Session {
    let Some(mtm) = MainThreadMarker::new() else {
        sink.failed(TrayError::Platform(
            "the tray must be shown from the main thread".into(),
        ));
        return Session { shown: None };
    };
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    let shown = Shown {
        item,
        target: TrayTarget::new(mtm, sink),
    };
    apply(mtm, &shown, icon);
    Session { shown: Some(shown) }
}

impl Session {
    /// Rebuilds picture, tooltip and menu on the same status item. Off the
    /// main thread nothing can be touched, so the call does nothing.
    pub(super) fn update(&mut self, icon: &TrayIcon) {
        if let (Some(shown), Some(mtm)) = (&self.shown, MainThreadMarker::new()) {
            apply(mtm, shown, icon);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let Some(shown) = self.shown.take() else {
            return;
        };
        match MainThreadMarker::new() {
            // Remove the item first: its menu points at the target, which is
            // released when `shown` drops.
            Some(_) => NSStatusBar::systemStatusBar().removeStatusItem(&shown.item),
            // Off the main thread the item cannot be removed safely and its
            // menu could still send to the target. Leak both.
            None => std::mem::forget(shown),
        }
    }
}
