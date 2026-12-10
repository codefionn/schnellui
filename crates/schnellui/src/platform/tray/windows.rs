//! A notification area icon from `Shell_NotifyIconW`, owned by a hidden window on a
//! thread of its own.
//!
//! The shell talks to a tray icon through a window: clicks arrive as a
//! callback message (`WM_APP_NOTIFY` here) posted to the window that added
//! the icon. So the thread registers a window class, creates a hidden
//! top-level window, adds the icon and loops on `GetMessageW`. The window is a
//! real top-level one, not a message-only window, because `TrackPopupMenu` only
//! closes its menu on an outside click when its owner can be the foreground
//! window.
//!
//! The icon asks for `NOTIFYICON_VERSION_4`. Then a left click arrives as
//! `NIN_SELECT`, Enter or Space as `NIN_KEYSELECT`, and a right click or Shift+F10
//! as `WM_CONTEXTMENU` with the anchor point in `wParam`. A shell that refuses
//! version 4 sends plain mouse messages instead, so the old `WM_LBUTTONUP` and
//! `WM_RBUTTONUP` are read then. Reading both sets at once would act twice on
//! one click, since version 4 sends the mouse messages too.
//!
//! The menu is built from the latest [`TrayIcon`] each time it opens, so
//! [`Session::update`] only has to swap picture and tooltip. Its command ids
//! are 1-based indices into a list of action ids built along with it.
//!
//! When Explorer restarts it broadcasts the registered `TaskbarCreated`
//! message to top-level windows, and the thread adds the icon again.
//!
//! This file is type-checked from other hosts but has not run on Windows.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use windows_sys::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NINF_KEY, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
    NOTIFY_ICON_MESSAGE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, HICON, HMENU, ICONINFO, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MSG, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CLOSE, WM_CONTEXTMENU,
    WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};

use super::{Sink, TrayError, TrayIcon, TrayImage, TrayItem};

pub(super) const SUPPORTED: bool = true;

/// The shell's callback message for clicks on the icon.
const WM_APP_NOTIFY: u32 = WM_APP + 1;
/// `Session::update` stored a new icon: show its picture and tooltip.
const WM_APP_UPDATE: u32 = WM_APP + 2;
/// The session was dropped: take the icon down and end the thread.
const WM_APP_STOP: u32 = WM_APP + 3;
/// `NIN_SELECT | NINF_KEY`, which windows-sys does not name.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
/// The id of our one icon on its window.
const ICON_ID: u32 = 1;
/// `szTip` holds 128 UTF-16 units including the terminating 0.
const TIP_UNITS: usize = 127;

/// The id of the registered `TaskbarCreated` message, the same in every
/// thread of the process. 0 until registered.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// What the session and the window thread share.
struct Shared {
    /// The latest icon the app asked for.
    latest: Mutex<TrayIcon>,
    /// The hidden window, null until it exists and again after it is gone.
    hwnd: AtomicPtr<c_void>,
    /// The session was dropped: a window created late is destroyed at once.
    stop: AtomicBool,
}

impl Shared {
    fn latest(&self) -> TrayIcon {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

pub(super) struct Session {
    shared: Arc<Shared>,
}

impl Session {
    pub(super) fn update(&mut self, icon: &TrayIcon) {
        self.shared
            .latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone_from(icon);
        // No window yet: the thread reads `latest` after it publishes the window.
        let hwnd = self.shared.hwnd.load(Ordering::SeqCst);
        if !hwnd.is_null() {
            // SAFETY: posting has no memory preconditions; it fails harmlessly
            // when the window is already gone.
            unsafe { PostMessageW(hwnd, WM_APP_UPDATE, 0, 0) };
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let hwnd = self.shared.hwnd.load(Ordering::SeqCst);
        if !hwnd.is_null() {
            // SAFETY: as in `update`.
            unsafe { PostMessageW(hwnd, WM_APP_STOP, 0, 0) };
        }
    }
}

pub(super) fn start(icon: &TrayIcon, sink: Arc<Sink>) -> Session {
    let shared = Arc::new(Shared {
        latest: Mutex::new(icon.clone()),
        hwnd: AtomicPtr::new(std::ptr::null_mut()),
        stop: AtomicBool::new(false),
    });
    let thread_shared = shared.clone();
    let spawned = std::thread::Builder::new()
        .name("schnellui-tray".into())
        .spawn({
            let sink = sink.clone();
            move || run(thread_shared, sink)
        });
    if let Err(error) = spawned {
        sink.failed(TrayError::Platform(error.to_string()));
    }
    Session { shared }
}

/// What the window procedure needs, kept per thread. Each tray has its own
/// thread, so each sees its own state.
struct State {
    shared: Arc<Shared>,
    sink: Arc<Sink>,
    /// The picture the shell shows now; null when building it failed.
    icon: HICON,
    /// The shell accepted `NOTIFYICON_VERSION_4`.
    version4: bool,
}

impl Drop for State {
    fn drop(&mut self) {
        destroy_icon(self.icon);
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Runs `f` on this thread's state. `None` when there is none or it is
/// borrowed already. The window procedure can be entered again from inside a
/// system call, so callers copy what they need out and make no system calls
/// inside `f`; a panic here would abort, since it would cross the system's
/// stack frames.
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE
        .try_with(|cell| {
            let mut state = cell.try_borrow_mut().ok()?;
            state.as_mut().map(f)
        })
        .ok()
        .flatten()
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn os_error(what: &str) -> TrayError {
    TrayError::Platform(format!("{what}: {}", std::io::Error::last_os_error()))
}

fn run(shared: Arc<Shared>, sink: Arc<Sink>) {
    let class_name = wide("SchnellUiTrayWindow");
    // SAFETY: every pointer passed below points at a live, 0-terminated
    // UTF-16 buffer or a fully initialized struct that outlives the call.
    // The window procedure matches `WNDPROC`.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class_name.as_ptr(),
            ..Default::default()
        };
        // A second tray in the process finds the class registered already,
        // with the same procedure. It stays registered until the process ends.
        if RegisterClassExW(&class) == 0
            && std::io::Error::last_os_error().raw_os_error()
                != Some(ERROR_CLASS_ALREADY_EXISTS as i32)
        {
            sink.failed(os_error("RegisterClassExW"));
            return;
        }
        let taskbar_created = wide("TaskbarCreated");
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(taskbar_created.as_ptr()),
            Ordering::SeqCst,
        );
        let title = wide(shared.latest().id());
        // Never shown. The tool window style keeps it off the taskbar and
        // Alt+Tab even so.
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        sink.failed(os_error("CreateWindowExW"));
        return;
    }
    // Published before the stop check: a drop that misses the window sets
    // `stop` first, and one that sees it posts `WM_APP_STOP` to it.
    shared.hwnd.store(hwnd, Ordering::SeqCst);
    if shared.stop.load(Ordering::SeqCst) {
        shared.hwnd.store(std::ptr::null_mut(), Ordering::SeqCst);
        // SAFETY: the window belongs to this thread and was just created.
        unsafe { DestroyWindow(hwnd) };
        return;
    }

    let icon = shared.latest();
    let picture = match create_icon(icon.image()) {
        Ok(picture) => picture,
        Err(error) => {
            sink.failed(error);
            std::ptr::null_mut()
        }
    };
    let installed = STATE.try_with(|cell| {
        *cell.borrow_mut() = Some(State {
            shared: shared.clone(),
            sink: sink.clone(),
            icon: picture,
            version4: false,
        });
    });
    if installed.is_err() {
        // SAFETY: as above.
        unsafe { DestroyWindow(hwnd) };
        shared.hwnd.store(std::ptr::null_mut(), Ordering::SeqCst);
        return;
    }
    // Explorer may not run yet, early in a session. `TaskbarCreated` adds the
    // icon once it does.
    if !add(hwnd) {
        sink.failed(os_error("Shell_NotifyIconW(NIM_ADD)"));
    }

    // SAFETY: `msg` is plain data the calls fill in and read; a null window
    // means every window of this thread.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        // 0 is WM_QUIT, -1 an error; both end the loop.
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    shared.hwnd.store(std::ptr::null_mut(), Ordering::SeqCst);
    // Destroys the picture.
    let _ = STATE.try_with(|cell| cell.borrow_mut().take());
}

/// The `NOTIFYICONDATAW` that names our icon, with picture and tooltip.
fn icon_data(hwnd: HWND, picture: HICON, tooltip: &str) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP,
        uCallbackMessage: WM_APP_NOTIFY,
        hIcon: picture,
        szTip: tip(tooltip),
        ..Default::default()
    }
}

fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    // SAFETY: `data` is a fully initialized struct with the right `cbSize`.
    unsafe { Shell_NotifyIconW(message, data) != 0 }
}

/// Adds the icon and asks for version 4. `false` when the shell refused.
fn add(hwnd: HWND) -> bool {
    let Some((picture, shared)) = with_state(|state| (state.icon, state.shared.clone())) else {
        return false;
    };
    let data = icon_data(hwnd, picture, shared.latest().tooltip_text());
    if !notify(NIM_ADD, &data) {
        return false;
    }
    let mut version = NOTIFYICONDATAW {
        cbSize: data.cbSize,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    };
    version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    let version4 = notify(NIM_SETVERSION, &version);
    with_state(|state| state.version4 = version4);
    true
}

/// Shows the latest picture and tooltip.
fn refresh(hwnd: HWND) {
    let Some((sink, shared)) = with_state(|state| (state.sink.clone(), state.shared.clone()))
    else {
        return;
    };
    let icon = shared.latest();
    let picture = match create_icon(icon.image()) {
        Ok(picture) => picture,
        Err(error) => {
            sink.failed(error);
            return;
        }
    };
    let Some(old) = with_state(|state| std::mem::replace(&mut state.icon, picture)) else {
        destroy_icon(picture);
        return;
    };
    // A failure means the icon is not there (Explorer is restarting); it is
    // added again with the new picture on `TaskbarCreated`.
    notify(NIM_MODIFY, &icon_data(hwnd, picture, icon.tooltip_text()));
    // The shell has its own copy now.
    destroy_icon(old);
}

fn remove(hwnd: HWND) {
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    };
    notify(NIM_DELETE, &data);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_created = TASKBAR_CREATED.load(Ordering::SeqCst);
    match msg {
        WM_APP_NOTIFY => {
            clicked(hwnd, wparam, lparam);
            0
        }
        WM_APP_UPDATE => {
            refresh(hwnd);
            0
        }
        WM_APP_STOP => {
            // SAFETY: the window belongs to this thread.
            unsafe { DestroyWindow(hwnd) };
            0
        }
        // Only the session takes the icon down. A close sent from outside,
        // as by taskkill without /F, is for the app's own windows.
        WM_CLOSE => 0,
        WM_DESTROY => {
            remove(hwnd);
            // SAFETY: no preconditions; it posts WM_QUIT to this thread.
            unsafe { PostQuitMessage(0) };
            0
        }
        _ if msg != 0 && msg == taskbar_created => {
            add(hwnd);
            0
        }
        // SAFETY: the arguments are the ones the system passed in.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Handles the shell's callback message.
fn clicked(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    let Some((version4, sink, shared)) =
        with_state(|state| (state.version4, state.sink.clone(), state.shared.clone()))
    else {
        return;
    };
    if version4 {
        // LOWORD(lParam) is the event, HIWORD the icon id. wParam holds the
        // anchor point in screen coordinates, as two signed 16-bit halves.
        match (lparam as u32) & 0xFFFF {
            NIN_SELECT | NIN_KEYSELECT => sink.activated(),
            WM_CONTEXTMENU => {
                let x = i32::from(wparam as u16 as i16);
                let y = i32::from((wparam >> 16) as u16 as i16);
                show_menu(hwnd, Some(POINT { x, y }), &sink, &shared);
            }
            _ => {}
        }
    } else {
        // The old protocol: lParam is the mouse message itself.
        match lparam as u32 {
            WM_LBUTTONUP => sink.activated(),
            WM_RBUTTONUP => show_menu(hwnd, None, &sink, &shared),
            _ => {}
        }
    }
}

/// Shows the menu of the latest icon at `anchor`, or at the pointer, and
/// reports the chosen action.
fn show_menu(hwnd: HWND, anchor: Option<POINT>, sink: &Sink, shared: &Shared) {
    let icon = shared.latest();
    if icon.items().is_empty() {
        return;
    }
    let mut ids = Vec::new();
    let menu = build_menu(icon.items(), &mut ids);
    if menu.is_null() {
        sink.failed(os_error("CreatePopupMenu"));
        return;
    }
    // SAFETY: `menu` is a live menu this function owns and destroys at the
    // end; `hwnd` is this thread's window; `point` is a valid out pointer.
    let chosen = unsafe {
        let point = anchor.or_else(|| {
            let mut point = POINT { x: 0, y: 0 };
            (GetCursorPos(&mut point) != 0).then_some(point)
        });
        let chosen = match point {
            Some(point) => {
                // Without this the menu does not close on a click elsewhere.
                SetForegroundWindow(hwnd);
                let chosen = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                    point.x,
                    point.y,
                    0,
                    hwnd,
                    std::ptr::null(),
                );
                // Makes the menu work the second time; see the remarks of
                // TrackPopupMenu.
                PostMessageW(hwnd, WM_NULL, 0, 0);
                chosen
            }
            None => 0,
        };
        // Also destroys the submenus.
        DestroyMenu(menu);
        chosen
    };
    // 0 means the menu closed without a choice.
    let id = usize::try_from(chosen)
        .ok()
        .and_then(|command| command.checked_sub(1))
        .and_then(|index| ids.get(index));
    if let Some(id) = id {
        sink.item(id);
    }
}

/// A popup menu of `items`, or null when it cannot be created. Each action
/// gets the command id `ids.len()` after its id is pushed onto `ids`.
fn build_menu(items: &[TrayItem], ids: &mut Vec<String>) -> HMENU {
    // SAFETY: no preconditions.
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return menu;
    }
    for item in items {
        // SAFETY: `menu` is live; labels are 0-terminated buffers that outlive
        // each call, and the system copies them.
        unsafe {
            match item {
                TrayItem::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                }
                TrayItem::Action(action) => {
                    ids.push(action.id().to_owned());
                    let mut flags = MF_STRING;
                    if !action.is_enabled() {
                        flags |= MF_GRAYED;
                    }
                    if action.checked_state() == Some(true) {
                        flags |= MF_CHECKED;
                    }
                    let label = wide(&menu_label(action.label()));
                    AppendMenuW(menu, flags, ids.len(), label.as_ptr());
                }
                TrayItem::Submenu { label, items } => {
                    let submenu = build_menu(items, ids);
                    if submenu.is_null() {
                        continue;
                    }
                    let mut flags = MF_STRING | MF_POPUP;
                    if items.is_empty() {
                        flags |= MF_GRAYED;
                    }
                    let label = wide(&menu_label(label));
                    // With MF_POPUP the id is the submenu handle. The parent
                    // owns it from here on.
                    if AppendMenuW(menu, flags, submenu as usize, label.as_ptr()) == 0 {
                        DestroyMenu(submenu);
                    }
                }
            }
        }
    }
    menu
}

/// Menus read `&` as the mnemonic mark: double it to show it.
fn menu_label(label: &str) -> String {
    label.replace('&', "&&")
}

/// The tooltip as a 0-terminated `szTip`, cut to 127 units without splitting a
/// surrogate pair.
fn tip(text: &str) -> [u16; 128] {
    let mut out = [0u16; 128];
    let mut len = 0;
    for ch in text.chars() {
        let mut units = [0u16; 2];
        let units = ch.encode_utf16(&mut units);
        if len + units.len() > TIP_UNITS {
            break;
        }
        out[len..len + units.len()].copy_from_slice(units);
        len += units.len();
    }
    out
}

fn destroy_icon(picture: HICON) {
    if !picture.is_null() {
        // SAFETY: the icon came from `CreateIconIndirect` and is destroyed once.
        unsafe { DestroyIcon(picture) };
    }
}

/// An icon from the picture: a 32-bit top-down DIB with premultiplied BGRA
/// plus an all-zero monochrome mask, which the system ignores where the
/// colour bitmap has alpha.
fn create_icon(image: &TrayImage) -> Result<HICON, TrayError> {
    let width = image.width() as i32;
    let height = image.height() as i32;
    let pixels = image.bgra_premultiplied();
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        // Negative: the first row is the top one.
        biHeight: -height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..Default::default()
    };
    let info = BITMAPINFO {
        bmiHeader: header,
        ..Default::default()
    };
    // Monochrome rows are padded to 16 bits.
    let mask_stride = (image.width() as usize).div_ceil(16) * 2;
    let mask_bits = vec![0u8; mask_stride * image.height() as usize];
    // SAFETY: `info` describes a `width × height` 32-bit DIB, so the section
    // has exactly `pixels.len()` bytes at `bits`. `mask_bits` holds a full
    // monochrome bitmap of the same size. Both bitmaps are deleted here once
    // `CreateIconIndirect` has copied them.
    unsafe {
        let mut bits: *mut c_void = std::ptr::null_mut();
        // The device context is only read for DIB_PAL_COLORS.
        let color = CreateDIBSection(
            std::ptr::null_mut(),
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if color.is_null() || bits.is_null() {
            let error = os_error("CreateDIBSection");
            if !color.is_null() {
                DeleteObject(color);
            }
            return Err(error);
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
        let mask = CreateBitmap(width, height, 1, 1, mask_bits.as_ptr().cast());
        if mask.is_null() {
            let error = os_error("CreateBitmap");
            DeleteObject(color);
            return Err(error);
        }
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let picture = CreateIconIndirect(&icon_info);
        let error = picture.is_null().then(|| os_error("CreateIconIndirect"));
        DeleteObject(mask);
        DeleteObject(color);
        match error {
            Some(error) => Err(error),
            None => Ok(picture),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_keep_their_ampersands() {
        assert_eq!(menu_label("Rock & Roll"), "Rock && Roll");
    }

    #[test]
    fn tooltips_are_cut_without_splitting_a_pair() {
        let short = tip("Hi");
        assert_eq!(&short[..3], &[u16::from(b'H'), u16::from(b'i'), 0]);
        // 126 units, then a pair that would end at unit 128: it is left out.
        let long = format!("{}😀", "a".repeat(126));
        let cut = tip(&long);
        assert_eq!(cut[125], u16::from(b'a'));
        assert_eq!(cut[126], 0);
        assert_eq!(cut[127], 0);
        let full = tip(&"b".repeat(200));
        assert_eq!(full[126], u16::from(b'b'));
        assert_eq!(full[127], 0);
    }
}
