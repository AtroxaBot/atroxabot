//! Windows: a low-level keyboard hook for the keys, a layered window for the picture, and Ctrl+V for the
//! words, all by hand over user32 and gdi32.
//!
//! The hook and the window live on a thread of their own ([`Desk`]), which does nothing that takes time:
//! while it looks at a key, the key has reached nobody, and a hook that is slow is taken out by Windows
//! without a word. That is also why it is put in again when it has heard nothing though somebody types.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use winit::keyboard::{KeyCode, PhysicalKey};
use winit::platform::scancode::PhysicalKeyExtScancode;

use atroxabot_core::speech::{Before, Speech, placed};

use super::chord::{Chord, Mods, Pressed, Watcher};
use super::{Pasted, Picture, Screen};
use crate::log;

pub mod before;
mod com;
mod promise;
pub mod quiet;

type Handle = *mut c_void;
type Procedure = unsafe extern "system" fn(Handle, u32, usize, isize) -> isize;
type HookProcedure = unsafe extern "system" fn(i32, usize, isize) -> isize;

const WM_QUIT: u32 = 0x0012;
const WM_TIMER: u32 = 0x0113;
const WM_APP: u32 = 0x8000;
/// Orders wait for the thread.
const ORDERS: u32 = WM_APP + 1;
/// A key that means nothing is to be pressed, so that letting go of Alt or Win opens no menu.
const MASK: u32 = WM_APP + 2;
const WH_KEYBOARD_LL: i32 = 13;
const LLKHF_EXTENDED: u32 = 0x01;
/// A program pressed the key, not a keyboard.
const LLKHF_INJECTED: u32 = 0x10;
const LLKHF_UP: u32 = 0x80;
/// The scan code of the Ctrl that Windows itself presses with `AltGr`.
const ALTGR_CTRL: u32 = 0x21D;
const MAPVK_VK_TO_VSC_EX: u32 = 4;
const INPUT_KEYBOARD: u32 = 1;
const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_INSERT: u16 = 0x2D;
const VK_V: u16 = 0x56;
/// No key, but a character a program types: its scan code is the character.
const VK_PACKET: u32 = 0xE7;
/// A virtual key that is assigned to nothing.
const VK_NOTHING: u16 = 0xE8;
/// The modifiers' virtual keys: Shift, Ctrl, Alt and Win, the left of each first.
const SIDES: [(i32, KeyCode); 8] = [
    (0xA0, KeyCode::ShiftLeft),
    (0xA1, KeyCode::ShiftRight),
    (0xA2, KeyCode::ControlLeft),
    (0xA3, KeyCode::ControlRight),
    (0xA4, KeyCode::AltLeft),
    (0xA5, KeyCode::AltRight),
    (0x5B, KeyCode::SuperLeft),
    (0x5C, KeyCode::SuperRight),
];
/// What the app's own key presses carry, so that the hook lets them by ("Atro").
const OURS: usize = 0x4174_726F;
const WS_POPUP: u32 = 0x8000_0000;
/// Layered, seen through by the mouse, on top, in no task list, and never given the keyboard.
const PILL_STYLE: u32 = 0x0008_0000 | 0x0000_0020 | 0x0000_0008 | 0x0000_0080 | 0x0800_0000;
const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
/// `SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE`.
const ONLY_ON_TOP: u32 = 0x0001 | 0x0002 | 0x0010;
const ULW_ALPHA: u32 = 2;
const AC_SRC_ALPHA: u8 = 1;
const MONITOR_DEFAULTTONEAREST: u32 = 2;
const THREAD_PRIORITY_HIGHEST: i32 = 2;
const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x0002;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_ELEVATION: i32 = 20;

/// How often the hook is looked after, in milliseconds.
const LOOK_AFTER: u32 = 5_000;
/// A hook that heard nothing for this long though there was input is put in again, in milliseconds.
const DEAF: u32 = 10_000;
/// How long the user may still hold keys before the words are pasted with Ctrl+V.
const LET_GO: Duration = Duration::from_secs(2);
/// How long a program has at least to take what is on the clipboard before what was there is put back:
/// all there is where it cannot be told who read it ([`promise`]).
const TAKES: Duration = Duration::from_millis(500);
/// The same for a window onto another computer, whose clipboard follows later; and how long before Ctrl+V.
const TAKES_REMOTE: Duration = Duration::from_secs(3);
const BEFORE_REMOTE: Duration = Duration::from_millis(400);
/// What the user is told when no program read the words.
const NOT_TAKEN: &str = "Nothing took it there. Press Ctrl+V";
/// What is on the clipboard is put back only up to this many bytes.
const LARGEST: usize = 64 * 1024 * 1024;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct Area {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct Msg {
    window: Handle,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: Point,
    private: u32,
}

#[repr(C)]
struct WindowClass {
    style: u32,
    procedure: Procedure,
    class_extra: i32,
    window_extra: i32,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu_name: *const u16,
    class_name: *const u16,
}

/// `KBDLLHOOKSTRUCT`.
#[repr(C)]
struct KeyEvent {
    virtual_key: u32,
    scan: u32,
    flags: u32,
    time: u32,
    extra: usize,
}

/// `INPUT` with a `KEYBDINPUT` in it, as large as its largest part (40 bytes): the key starts where a
/// pointer may, eight bytes in.
#[repr(C)]
struct Input {
    kind: u32,
    key: KeyInput,
    rest: [u8; 8],
}

/// `KEYBDINPUT`.
#[repr(C)]
struct KeyInput {
    virtual_key: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}

#[repr(C)]
struct MonitorInfo {
    size: u32,
    monitor: Area,
    work: Area,
    flags: u32,
}

#[repr(C)]
struct LastInput {
    size: u32,
    time: u32,
}

#[repr(C)]
#[derive(Default)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image: u32,
    across: i32,
    down: i32,
    used: u32,
    important: u32,
    colors: u32,
}

#[repr(C)]
struct Blend {
    operation: u8,
    flags: u8,
    constant_alpha: u8,
    format: u8,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowsHookExW(kind: i32, procedure: HookProcedure, module: Handle, thread: u32) -> Handle;
    fn UnhookWindowsHookEx(hook: Handle) -> i32;
    fn CallNextHookEx(hook: Handle, code: i32, wparam: usize, lparam: isize) -> isize;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn MapVirtualKeyW(code: u32, kind: u32) -> u32;
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    fn GetLastInputInfo(info: *mut LastInput) -> i32;
    fn GetMessageW(message: *mut Msg, window: Handle, min: u32, max: u32) -> i32;
    fn PeekMessageW(message: *mut Msg, window: Handle, min: u32, max: u32, remove: u32) -> i32;
    fn DispatchMessageW(message: *const Msg) -> isize;
    fn PostThreadMessageW(thread: u32, message: u32, wparam: usize, lparam: isize) -> i32;
    fn SetTimer(window: Handle, id: usize, every: u32, call: *const c_void) -> usize;
    fn RegisterClassW(class: *const WindowClass) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Handle,
        menu: Handle,
        instance: Handle,
        param: *mut c_void,
    ) -> Handle;
    fn DestroyWindow(window: Handle) -> i32;
    fn DefWindowProcW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
    fn ShowWindow(window: Handle, how: i32) -> i32;
    fn SetWindowPos(window: Handle, after: Handle, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn UpdateLayeredWindow(
        window: Handle,
        screen: Handle,
        at: *const Point,
        size: *const Point,
        source: Handle,
        from: *const Point,
        key: u32,
        blend: *const Blend,
        flags: u32,
    ) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn MonitorFromPoint(point: Point, otherwise: u32) -> Handle;
    fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfo) -> i32;
    fn GetForegroundWindow() -> Handle;
    fn GetClassNameW(window: Handle, name: *mut u16, length: i32) -> i32;
    fn GetWindowThreadProcessId(window: Handle, process: *mut u32) -> u32;
    fn OpenClipboard(owner: Handle) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn EnumClipboardFormats(after: u32) -> u32;
    fn GetClipboardData(format: u32) -> Handle;
    fn SetClipboardData(format: u32, memory: Handle) -> Handle;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(of: Handle) -> Handle;
    fn DeleteDC(context: Handle) -> i32;
    fn CreateDIBSection(
        context: Handle,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: Handle,
        offset: u32,
    ) -> Handle;
    fn SelectObject(context: Handle, object: Handle) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(monitor: Handle, kind: i32, across: *mut u32, down: *mut u32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentThread() -> Handle;
    fn SetThreadPriority(thread: Handle, priority: i32) -> i32;
    fn GetTickCount() -> u32;
    fn GlobalAlloc(flags: u32, size: usize) -> Handle;
    fn GlobalFree(memory: Handle) -> Handle;
    fn GlobalLock(memory: Handle) -> *mut c_void;
    fn GlobalUnlock(memory: Handle) -> i32;
    fn GlobalSize(memory: *const c_void) -> usize;
    fn OpenProcess(access: u32, inherit: i32, process: u32) -> Handle;
    fn GetCurrentProcess() -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(token: Handle, class: i32, info: *mut c_void, length: u32, needed: *mut u32) -> i32;
}

/// `text` as Windows takes it.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// What the thread is told.
enum Order {
    Keys(Option<Chord>, Option<Chord>),
    Escape(bool),
    Dictating(bool),
    Choose(bool),
    Show(Option<Picture>),
}

/// The thread that watches the keys and shows the picture. Dropping it takes both away.
pub struct Desk {
    thread: Option<JoinHandle<()>>,
    id: u32,
    orders: Sender<Order>,
}

impl Desk {
    /// Starts it. `tell` hears what the user presses.
    pub fn new(tell: impl Fn(Pressed) + Send + 'static) -> Result<Self, String> {
        let (orders, received) = mpsc::channel();
        let (started, id) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("atroxabot-keys".into())
            .spawn(move || {
                let mut message = empty();
                // SAFETY: plain calls; the peek gives the thread its message queue before anyone posts to it.
                let id = unsafe {
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                    PeekMessageW(&raw mut message, null_mut(), 0, 0, 0);
                    GetCurrentThreadId()
                };
                let _ = started.send(id);
                watch(tell, &received);
            })
            .map_err(|e| e.to_string())?;
        let id = id.recv().map_err(|e| e.to_string())?;
        Ok(Self { thread: Some(thread), id, orders })
    }

    fn order(&self, order: Order) {
        if self.orders.send(order).is_ok() {
            // SAFETY: a message without pointers, to a thread whose queue exists.
            unsafe { PostThreadMessageW(self.id, ORDERS, 0, 0) };
        }
    }

    /// The keys to watch for.
    pub fn keys(&self, dictate: Option<Chord>, again: Option<Chord>) {
        self.order(Order::Keys(dictate, again));
    }

    /// Whether Esc is taken too.
    pub fn take_escape(&self, on: bool) {
        self.order(Order::Escape(on));
    }

    /// Whether the user dictates: another program that writes meanwhile is told of ([`Pressed::Written`]).
    pub fn dictating(&self, on: bool) {
        self.order(Order::Dictating(on));
    }

    /// Whether the user chooses their keys.
    pub fn choose(&self, on: bool) {
        self.order(Order::Choose(on));
    }

    /// The picture to show; none to take it away.
    pub fn show(&self, picture: Option<Picture>) {
        self.order(Order::Show(picture));
    }

    /// What keeps it from working: nothing does here.
    #[expect(clippy::unused_self, reason = "the same call on every platform")]
    pub fn trouble(&self) -> Option<String> {
        None
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        // SAFETY: a message without pointers, to a thread whose queue exists.
        unsafe { PostThreadMessageW(self.id, WM_QUIT, 0, 0) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What the hook works with: its procedure is called on the thread that put it in.
struct Hooked {
    watcher: Watcher,
    tell: Box<dyn Fn(Pressed)>,
    /// When it last heard a key.
    heard: u32,
}

thread_local! {
    static HOOKED: RefCell<Option<Hooked>> = const { RefCell::new(None) };
}

fn empty() -> Msg {
    Msg { window: null_mut(), message: 0, wparam: 0, lparam: 0, time: 0, point: Point::default(), private: 0 }
}

/// Works with what the hook knows. Nothing while it is being worked with already.
fn hooked<T>(work: impl FnOnce(&mut Hooked) -> T) -> Option<T> {
    HOOKED.with(|hooked| hooked.try_borrow_mut().ok()?.as_mut().map(work))
}

/// The thread: watches the keys and shows the picture until it is told to quit.
fn watch(tell: impl Fn(Pressed) + 'static, orders: &Receiver<Order>) {
    // SAFETY: a plain call.
    let heard = unsafe { GetTickCount() };
    HOOKED.with(|hooked| {
        *hooked.borrow_mut() = Some(Hooked { watcher: Watcher::default(), tell: Box::new(tell), heard });
    });
    let mut hook = Hook(null_mut());
    let mut pill: Option<Pill> = None;
    // SAFETY: a timer of this thread's, which ends with it.
    unsafe { SetTimer(null_mut(), 0, LOOK_AFTER, null()) };
    let mut message = empty();
    // SAFETY: the message is ours, and the windows it may be for are this thread's.
    while unsafe { GetMessageW(&raw mut message, null_mut(), 0, 0) } > 0 {
        match (message.window.is_null(), message.message) {
            (true, ORDERS) => {}
            (true, MASK) => {
                press(&[(VK_NOTHING, true), (VK_NOTHING, false)]);
            }
            (true, WM_TIMER) => hook.look_after(),
            // SAFETY: as it was received.
            _ => {
                unsafe { DispatchMessageW(&raw const message) };
            }
        }
        // Of several pictures that wait only the last is worth showing.
        let mut picture = None;
        for order in orders.try_iter() {
            let told = match order {
                Order::Keys(dictate, again) => {
                    hooked(|hooked| (hooked.watcher.dictate, hooked.watcher.again) = (dictate, again))
                }
                Order::Escape(on) => hooked(|hooked| hooked.watcher.escape = on),
                // SAFETY: a plain call.
                Order::Dictating(on) => hooked(|hooked| hooked.watcher.dictate(on, unsafe { GetTickCount() })),
                Order::Choose(on) => hooked(|hooked| hooked.watcher.choose(on)),
                Order::Show(shown) => {
                    picture = Some(shown);
                    Some(())
                }
            };
            debug_assert!(told.is_some(), "only the hook itself works with what it knows, between messages");
        }
        match picture {
            Some(Some(picture)) => {
                if pill.is_none() {
                    pill = Pill::new();
                }
                if let Some(pill) = &mut pill {
                    pill.show(&picture);
                }
            }
            Some(None) => {
                if let Some(pill) = &mut pill {
                    pill.hide();
                }
            }
            None => {}
        }
        // With nothing to watch for there is no hook.
        let wanted =
            hooked(|Hooked { watcher, .. }| watcher.dictate.is_some() || watcher.again.is_some() || watcher.is_busy());
        hook.put_in(wanted == Some(true));
    }
    drop((hook, pill));
    HOOKED.with(|hooked| *hooked.borrow_mut() = None);
}

/// The keyboard hook, taken out when dropped.
struct Hook(Handle);

impl Hook {
    fn put_in(&mut self, wanted: bool) {
        if wanted && self.0.is_null() {
            // SAFETY: the procedure lives as long as the program, and the module is our own.
            self.0 = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, on_key, GetModuleHandleW(null()), 0) };
            if self.0.is_null() {
                log::error(format!("the keys cannot be watched: {}", std::io::Error::last_os_error()));
            }
        } else if !wanted {
            self.take_out();
        }
    }

    fn take_out(&mut self) {
        let hook = std::mem::replace(&mut self.0, null_mut());
        if !hook.is_null() {
            // SAFETY: it was put in by this thread and not taken out yet.
            unsafe { UnhookWindowsHookEx(hook) };
        }
    }

    /// Windows takes out a hook that once took too long, and says nothing: one that hears nothing while
    /// there is input is put in again. Also while keys count as down: one whose way up the hook no longer
    /// heard would otherwise keep it out for good, and with it every key of the user's.
    fn look_after(&mut self) {
        if self.0.is_null() {
            return;
        }
        let mut last = LastInput { size: size_of::<LastInput>() as u32, time: 0 };
        // SAFETY: the structure is ours and says its size.
        let (known, now) = unsafe { (GetLastInputInfo(&raw mut last) != 0, GetTickCount()) };
        let deaf = hooked(|hooked| {
            let silent = now.wrapping_sub(hooked.heard) > DEAF;
            let input = last.time.wrapping_sub(hooked.heard).cast_signed() > 0;
            let deaf = known && silent && input;
            if deaf {
                hooked.heard = now;
            }
            deaf
        });
        if deaf == Some(true) {
            self.take_out();
            self.put_in(true);
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.take_out();
    }
}

/// Called by Windows for every key, before any program sees it.
unsafe extern "system" fn on_key(code: i32, wparam: usize, lparam: isize) -> isize {
    if code == 0 {
        // SAFETY: with this code `lparam` is a `KBDLLHOOKSTRUCT`, for the length of the call.
        let event = unsafe { &*(lparam as *const KeyEvent) };
        if hears(event) {
            return 1;
        }
    }
    // SAFETY: passed on as it came.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// Follows a key. Returns whether it is kept from every other program.
fn hears(event: &KeyEvent) -> bool {
    if event.extra == OURS || event.scan == ALTGR_CTRL {
        return false;
    }
    let down = event.flags & LLKHF_UP == 0;
    // A character a program types is no key of the user's, whatever stands where a scan code would. That
    // it was written while they dictate is all that is said of it.
    if event.virtual_key == VK_PACKET {
        hooked(|hooked| {
            hooked.heard = event.time;
            let said = down.then(|| hooked.watcher.written(None, Mods::default(), event.time)).flatten();
            if let Some(pressed) = said {
                (hooked.tell)(pressed);
            }
        });
        return false;
    }
    let scan = match event.scan & 0xFF {
        // Pressed by a program that only named the key.
        // SAFETY: a plain call.
        0 => unsafe { MapVirtualKeyW(event.virtual_key, MAPVK_VK_TO_VSC_EX) },
        scan if event.flags & LLKHF_EXTENDED != 0 => scan | 0xE000,
        scan => scan,
    };
    let PhysicalKey::Code(key) = PhysicalKey::from_scancode(scan) else { return false };
    let mods = mods_after(key, down);
    let pressed_by_a_program = down && event.flags & LLKHF_INJECTED != 0;
    let verdict = hooked(|hooked| {
        hooked.heard = event.time;
        let written = pressed_by_a_program.then(|| hooked.watcher.written(Some(key), mods, event.time));
        if let Some(pressed) = written.flatten() {
            (hooked.tell)(pressed);
        }
        let verdict = hooked.watcher.key(key, down, mods, event.time);
        if let Some(pressed) = verdict.said {
            (hooked.tell)(pressed);
        }
        verdict
    });
    let Some(verdict) = verdict else { return false };
    if verdict.masks {
        // SAFETY: a message without pointers, to this very thread: not from within the hook.
        unsafe { PostThreadMessageW(GetCurrentThreadId(), MASK, 0, 0) };
    }
    verdict.taken
}

/// The modifiers that are down once `key` went `down` or up: Windows itself counts it only after this.
fn mods_after(key: KeyCode, down: bool) -> Mods {
    let held = SIDES.map(|(virtual_key, side)| {
        // SAFETY: a plain call.
        if side == key { down } else { unsafe { GetAsyncKeyState(virtual_key) < 0 } }
    });
    let [shift, right_shift, ctrl, right_ctrl, alt, right_alt, win, right_win] = held;
    // AltGr is the right Alt with a Ctrl that nobody pressed: neither, unless it is pressed for itself.
    let altgr = ctrl && right_alt;
    Mods {
        ctrl: right_ctrl || (ctrl && !altgr),
        alt: alt || (right_alt && (!altgr || key == KeyCode::AltRight)),
        shift: shift || right_shift,
        meta: win || right_win,
    }
}

/// Presses (or lets go of) `keys`, in one go. Returns whether all of it reached the system.
fn press(keys: &[(u16, bool)]) -> bool {
    let input = |(key, down): &(u16, bool)| {
        // SAFETY: a plain call.
        let scan = unsafe { MapVirtualKeyW(u32::from(*key), MAPVK_VK_TO_VSC_EX) };
        let extended = if *key == VK_INSERT { KEYEVENTF_EXTENDEDKEY } else { 0 };
        let flags = extended | if *down { 0 } else { KEYEVENTF_KEYUP };
        let key = KeyInput { virtual_key: *key, scan: (scan & 0xFF) as u16, flags, time: 0, extra: OURS };
        Input { kind: INPUT_KEYBOARD, key, rest: [0; 8] }
    };
    let inputs: Vec<Input> = keys.iter().map(input).collect();
    // SAFETY: the inputs are ours, with their true size.
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<Input>() as i32) };
    sent as usize == inputs.len()
}

/// A window that is a picture: no frame, on top of everything, and nothing to the mouse or the keyboard.
struct Pill {
    window: Handle,
    context: Handle,
    /// What the window is drawn from, with where its pixels are and its size.
    bitmap: Option<(Handle, *mut u8, (u32, u32))>,
    shown: bool,
}

impl Pill {
    fn new() -> Option<Self> {
        unsafe extern "system" fn procedure(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize {
            // SAFETY: passed on as it came.
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
        let (class, name) = (wide("AtroxaBotPill"), wide("AtroxaBot"));
        // SAFETY: the names outlive the calls, the procedure lives as long as the program, and a class that
        // is registered already only fails the registration.
        unsafe {
            let (no, instance) = (null_mut(), GetModuleHandleW(null()));
            let described = WindowClass {
                style: 0,
                procedure,
                class_extra: 0,
                window_extra: 0,
                instance,
                icon: no,
                cursor: no,
                background: no,
                menu_name: null(),
                class_name: class.as_ptr(),
            };
            RegisterClassW(&raw const described);
            let (class, name) = (class.as_ptr(), name.as_ptr());
            let window = CreateWindowExW(PILL_STYLE, class, name, WS_POPUP, 0, 0, 1, 1, no, no, instance, no);
            if window.is_null() {
                log::error(format!("what is dictated cannot be shown: {}", std::io::Error::last_os_error()));
                return None;
            }
            Some(Self { window, context: CreateCompatibleDC(no), bitmap: None, shown: false })
        }
    }

    /// Lets go of the bitmap.
    fn let_go(&mut self) {
        if let Some((bitmap, ..)) = self.bitmap.take() {
            // SAFETY: made by `fits`, and nothing draws from it after this.
            unsafe { DeleteObject(bitmap) };
        }
    }

    /// Has a bitmap of `size` to draw from, and says where its pixels are.
    fn fits(&mut self, size: (u32, u32)) -> Option<*mut u8> {
        if let Some((_, bits, _)) = self.bitmap.filter(|(.., known)| *known == size) {
            return Some(bits);
        }
        let info = BitmapInfo {
            size: size_of::<BitmapInfo>() as u32 - 4,
            width: size.0 as i32,
            // From the top down.
            height: -(size.1 as i32),
            planes: 1,
            bits: 32,
            ..BitmapInfo::default()
        };
        let mut bits = null_mut();
        // SAFETY: the description is ours and outlives the call.
        let bitmap = unsafe { CreateDIBSection(self.context, &raw const info, 0, &raw mut bits, null_mut(), 0) };
        if bitmap.is_null() || bits.is_null() {
            return None;
        }
        // SAFETY: both are ours, and the one before is in use no more once this is.
        unsafe { SelectObject(self.context, bitmap) };
        self.let_go();
        self.bitmap = Some((bitmap, bits.cast(), size));
        Some(bits.cast())
    }

    fn show(&mut self, picture: &Picture) {
        let (width, height) = picture.size;
        let bytes = width as usize * height as usize * 4;
        if bytes == 0 || picture.pixels.len() != bytes {
            return;
        }
        let Some(bits) = self.fits(picture.size) else { return };
        let (at, size) = (Point { x: picture.at.0, y: picture.at.1 }, Point { x: width as i32, y: height as i32 });
        let (from, blend) =
            (Point::default(), Blend { operation: 0, flags: 0, constant_alpha: 255, format: AC_SRC_ALPHA });
        let (at, size, from, blend) = (&raw const at, &raw const size, &raw const from, &raw const blend);
        // SAFETY: the bitmap holds exactly this many bytes, and everything pointed to outlives the calls.
        unsafe {
            std::ptr::copy_nonoverlapping(picture.pixels.as_ptr(), bits, bytes);
            UpdateLayeredWindow(self.window, null_mut(), at, size, self.context, from, 0, blend, ULW_ALPHA);
            if !std::mem::replace(&mut self.shown, true) {
                ShowWindow(self.window, SW_SHOWNOACTIVATE);
                // Over whatever else is on top.
                SetWindowPos(self.window, (-1_isize) as Handle, 0, 0, 0, 0, ONLY_ON_TOP);
            }
        }
    }

    fn hide(&mut self) {
        if std::mem::take(&mut self.shown) {
            // SAFETY: the window is ours.
            unsafe { ShowWindow(self.window, SW_HIDE) };
        }
    }
}

impl Drop for Pill {
    fn drop(&mut self) {
        // SAFETY: made by this thread and gone after this.
        unsafe {
            DestroyWindow(self.window);
            DeleteDC(self.context);
        }
        self.let_go();
    }
}

/// The screen the mouse is on.
pub fn screen() -> Option<Screen> {
    let (mut mouse, none) = (Point::default(), Area::default());
    let mut info = MonitorInfo { size: size_of::<MonitorInfo>() as u32, monitor: none, work: none, flags: 0 };
    let (mut across, mut down) = (96, 96);
    // SAFETY: everything pointed to is ours and outlives the calls.
    unsafe {
        GetCursorPos(&raw mut mouse);
        let monitor = MonitorFromPoint(mouse, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(monitor, &raw mut info) == 0 {
            return None;
        }
        GetDpiForMonitor(monitor, 0, &raw mut across, &raw mut down);
    }
    let Area { left, top, right, bottom } = info.work;
    Some(Screen { at: (left, top), size: (right - left, bottom - top), scale: across as f32 / 96.0 })
}

/// The name of `window`'s class.
fn class_of(window: Handle) -> String {
    let mut name = [0u16; 128];
    // SAFETY: the buffer is ours, with its true length.
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or_default()])
}

/// Whether `process` runs as administrator; `None` when it does not let itself be asked.
fn elevated(process: Handle) -> Option<bool> {
    let (mut token, mut on, mut needed) = (null_mut(), 0u32, 0u32);
    // SAFETY: the handle is closed here, and what is written to is ours with its true size.
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &raw mut token) == 0 {
            return None;
        }
        let said = GetTokenInformation(token, TOKEN_ELEVATION, (&raw mut on).cast(), 4, &raw mut needed);
        CloseHandle(token);
        (said != 0).then_some(on != 0)
    }
}

/// Whether the program of `window` runs as administrator and this one does not: Windows then lets no key
/// through to it.
fn out_of_reach(window: Handle) -> bool {
    // SAFETY: the handle is closed here, and the id is ours to write to.
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window, &raw mut id);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return false;
        }
        // One that does not let itself be asked is above us.
        let theirs = elevated(process).unwrap_or(true);
        CloseHandle(process);
        theirs && elevated(GetCurrentProcess()) != Some(true)
    }
}

/// The clipboard, with the window of this thread's that owns what is put on it and answers for what was
/// promised to it ([`promise`]). It is ours to change while it is open.
struct Clipboard {
    window: Handle,
    open: bool,
}

impl Clipboard {
    /// Opens it, waiting a moment for a program that has it open.
    fn open() -> Result<Self, String> {
        let mut clipboard = Self { window: promise::window(), open: false };
        if clipboard.reopen() { Ok(clipboard) } else { Err("Another program holds the clipboard.".to_owned()) }
    }

    /// Opens it again, waiting a moment for a program that has it open. Returns whether it is.
    fn reopen(&mut self) -> bool {
        for _ in 0..40 {
            // SAFETY: the window is ours.
            if self.open || unsafe { OpenClipboard(self.window) } != 0 {
                self.open = true;
                return true;
            }
            // Whoever has it open may be waiting for what this thread promised.
            promise::pump(Duration::from_millis(10));
        }
        false
    }

    /// Lets others have it, with what was put on it.
    fn close(&mut self) {
        if std::mem::replace(&mut self.open, false) {
            // SAFETY: opened by `reopen`.
            unsafe { CloseClipboard() };
        }
    }

    /// Whether what is on it is still what this put there: nothing was copied since.
    fn ours(&self) -> bool {
        promise::owns(self.window)
    }

    /// Promises `text` to it rather than putting it there: it is handed over when a program reads it,
    /// which tells that one did ([`promise::taken`]). The keys will go to `programs`. Returns whether the
    /// clipboard took the promise.
    fn promise(&self, text: &str, programs: Vec<u32>) -> bool {
        debug_assert!(self.open, "it is ours to change");
        promise::make(Self::units(text), programs);
        // SAFETY: the clipboard is open. Nothing is handed over yet, which is the promise; whether it was
        // taken shows in what the clipboard says it has.
        let promised = unsafe {
            SetClipboardData(CF_UNICODETEXT, null_mut());
            IsClipboardFormatAvailable(CF_UNICODETEXT) != 0
        };
        if !promised {
            promise::forget();
        }
        promised
    }

    /// `text` as the clipboard takes it: lines end the way Windows ends them.
    fn units(text: &str) -> Vec<u16> {
        wide(&text.replace("\r\n", "\n").replace('\n', "\r\n"))
    }

    /// Everything on it that can be put back as it is. `None` when that is too much.
    fn all(&self) -> Option<Vec<(u32, Vec<u8>)>> {
        debug_assert!(self.open, "it is ours to read");
        let (mut formats, mut total, mut format) = (Vec::new(), 0, 0);
        loop {
            // SAFETY: the clipboard is open.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                return Some(formats);
            }
            // Pictures and the like that are handles of the drawing system, not memory. Windows makes them
            // again from the memory that is there beside them.
            if matches!(format, 2 | 3 | 9 | 14 | 0x80..=0x8E | 0x200..=0x3FF) {
                continue;
            }
            // SAFETY: the clipboard is open, and what it gives stays its own: it is only read, at its size.
            unsafe {
                let memory = GetClipboardData(format);
                let size = if memory.is_null() { 0 } else { GlobalSize(memory) };
                total += size;
                if total > LARGEST {
                    return None;
                }
                let data = if size == 0 { null_mut() } else { GlobalLock(memory) };
                if !data.is_null() {
                    formats.push((format, std::slice::from_raw_parts(data.cast::<u8>(), size).to_vec()));
                    GlobalUnlock(memory);
                }
            }
        }
    }

    /// Puts `data` on it as `format`.
    fn put(&self, format: u32, data: &[u8]) -> bool {
        debug_assert!(self.open, "it is ours to change");
        // SAFETY: the memory is made here at its size and belongs to the clipboard once it took it.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
            let to = if memory.is_null() { null_mut() } else { GlobalLock(memory) };
            if to.is_null() {
                return false;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), to.cast::<u8>(), data.len());
            GlobalUnlock(memory);
            let taken = !SetClipboardData(format, memory).is_null();
            if !taken {
                GlobalFree(memory);
            }
            taken
        }
    }

    /// Takes off it what is there. `passing`: what comes instead is not for the clipboard's history or
    /// another computer, as it only comes by or was there before.
    fn clear(&self, passing: bool) {
        // SAFETY: the clipboard is open.
        unsafe { EmptyClipboard() };
        if !passing {
            return;
        }
        let names = [
            "ExcludeClipboardContentFromMonitorProcessing",
            "CanIncludeInClipboardHistory",
            "CanUploadToCloudClipboard",
        ];
        for name in names {
            let name = wide(name);
            // SAFETY: the name outlives the call.
            let format = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
            self.put(format, &0u32.to_le_bytes());
        }
    }

    /// Puts `text` on it.
    fn write(&self, text: &str) -> bool {
        debug_assert!(self.open, "it is ours to change");
        promise::hand_over(&Self::units(text))
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.close();
        // SAFETY: a window of this thread's. Should it go with a promise nobody asked for, it is asked
        // now, and keeps it.
        unsafe { DestroyWindow(self.window) };
        promise::forget();
    }
}

/// Puts `text` on the clipboard, to stay there. `why`: what the user is to know of it.
fn copy(text: &str, why: &str) -> Result<Pasted, String> {
    let clipboard = Clipboard::open()?;
    clipboard.clear(false);
    if clipboard.write(text) { Ok(Pasted::Copied(why.to_owned())) } else { Err("It could not be copied.".to_owned()) }
}

/// Puts `said` where the user types; or, with no `paste` or nowhere to type, on the clipboard. Where it is
/// typed it is fitted to what stands before it, if the program says what does ([`super::before`],
/// [`placed`]); where the program does not, and on the clipboard, it is as `how` the user speaks says.
/// What was on the clipboard is back once the program has read the words; when none did, they stay there
/// and the user is told ([`promise`]). Blocks for about as long as the program in front takes: not for the
/// thread that draws.
pub fn paste(said: &str, paste: bool, how: &Speech) -> Result<Pasted, String> {
    // On the clipboard nothing stands before it.
    let copied = placed(said, &Before::Unseen, how);
    let text = copied.as_str();
    if !paste {
        return copy(text, "");
    }
    // SAFETY: a plain call.
    let window = unsafe { GetForegroundWindow() };
    let class = class_of(window);
    if window.is_null() || matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd") {
        return copy(text, "Copied. Press Ctrl+V where you want it");
    }
    if out_of_reach(window) {
        return copy(text, "That program runs as administrator. Press Ctrl+V");
    }
    if !let_go() {
        return copy(text, "Keys were held down. Press Ctrl+V");
    }
    let remote = class == "TscShellContainerClass";
    // Asked now, with the keys let go of: this is where the words will stand.
    let typed = placed(said, &super::before(), how);
    let mut clipboard = Clipboard::open()?;
    let before = clipboard.all();
    clipboard.clear(true);
    // Promised, the words are asked for as a program reads them. Where Windows takes no promise they are
    // put there, and waited for as long as it always was.
    let promised = clipboard.promise(&typed, promise::programs_of(window));
    if !promised && !clipboard.write(&typed) {
        return Err("It could not be put on the clipboard.".to_owned());
    }
    clipboard.close();
    if remote {
        promise::pump(BEFORE_REMOTE);
    }
    // Terminals of another world, where Ctrl+V is a character.
    let keys = if matches!(class.as_str(), "mintty" | "PuTTY") {
        [(VK_SHIFT, true), (VK_INSERT, true), (VK_INSERT, false), (VK_SHIFT, false)]
    } else {
        [(VK_CONTROL, true), (VK_V, true), (VK_V, false), (VK_CONTROL, false)]
    };
    promise::pressed();
    if !press(&keys) {
        drop(clipboard);
        return copy(text, "It could not be typed there. Press Ctrl+V");
    }
    let usual = if remote { TAKES_REMOTE } else { TAKES };
    let taken = if promised {
        promise::taken(usual)
    } else {
        promise::pump(usual);
        promise::Taken::Unknown
    };
    // If something was copied since, that is what belongs there now.
    if !clipboard.ours() || !clipboard.reopen() || !clipboard.ours() {
        return Ok(Pasted::There);
    }
    if taken == promise::Taken::Never {
        // Nobody read them: nothing was pasted. They stay, as they were heard, for the user to paste.
        clipboard.clear(false);
        return if clipboard.write(text) { Ok(Pasted::Copied(NOT_TAKEN.to_owned())) } else { Ok(Pasted::There) };
    }
    if let Some(before) = before {
        clipboard.clear(!before.is_empty());
        for (format, data) in before {
            clipboard.put(format, &data);
        }
    }
    Ok(Pasted::There)
}

/// Waits until the user holds no modifier: with one, Ctrl+V would be something else. Returns whether.
fn let_go() -> bool {
    let start = Instant::now();
    loop {
        // SAFETY: a plain call.
        if SIDES.iter().all(|(key, _)| unsafe { GetAsyncKeyState(*key) >= 0 }) {
            return true;
        }
        if start.elapsed() > LET_GO {
            return false;
        }
        thread::sleep(Duration::from_millis(8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_windows_is_handed_has_its_size() {
        assert_eq!(size_of::<Input>(), 40);
        assert_eq!((std::mem::offset_of!(Input, key), size_of::<KeyInput>()), (8, 24));
        assert_eq!(size_of::<KeyEvent>(), 24);
        assert_eq!(size_of::<BitmapInfo>(), 44, "a header of 40 bytes and one colour");
        assert_eq!(size_of::<MonitorInfo>(), 40);
    }

    #[test]
    fn the_desk_starts_and_stops_with_nothing_to_watch() {
        let desk = Desk::new(|_| {}).expect("a thread");
        desk.keys(None, None);
        desk.take_escape(true);
        desk.dictating(true);
        desk.show(None);
        assert!(screen().is_none_or(|screen| screen.scale > 0.4 && screen.size.0 > 0));
    }

    #[test]
    fn a_character_a_program_types_is_no_key_and_is_told_of_while_they_dictate() {
        use std::rc::Rc;
        let told = Rc::new(RefCell::new(Vec::new()));
        let hears_of = Rc::clone(&told);
        let mut watcher = Watcher::default();
        watcher.dictate = Chord::parse("F9");
        assert!(watcher.dictate.is_some());
        watcher.dictate(true, 1_000);
        HOOKED.with(|hooked| {
            let tell = Box::new(move |pressed| hears_of.borrow_mut().push(pressed));
            *hooked.borrow_mut() = Some(Hooked { watcher, tell, heard: 0 });
        });
        // The character 'C' stands where the scan code of F9 would: it is not the user's key,
        // and it reaches whoever it was typed for.
        let typed =
            |up: u32, time| KeyEvent { virtual_key: VK_PACKET, scan: 0x43, flags: LLKHF_INJECTED | up, time, extra: 0 };
        assert!(!hears(&typed(0, 1_100)));
        assert!(!hears(&typed(LLKHF_UP, 1_110)));
        assert!(!hears(&typed(0, 1_120)));
        assert_eq!(*told.borrow(), [Pressed::Written], "once, and no dictation began");
        assert_eq!(hooked(|hooked| hooked.heard), Some(1_120), "the hook did hear");
        // What the app itself types is never looked at.
        let ours = KeyEvent { extra: OURS, ..typed(0, 1_200) };
        assert!(!hears(&ours));
        // F9 itself is still the user's key (unless somebody holds a modifier down as this runs).
        let key = KeyEvent { virtual_key: 0x78, scan: 0x43, flags: 0, time: 1_300, extra: 0 };
        if mods_after(KeyCode::F9, true) == Mods::default() {
            assert!(hears(&key), "taken from the other programs");
            assert_eq!(*told.borrow(), [Pressed::Written, Pressed::Down]);
        }
        HOOKED.with(|hooked| *hooked.borrow_mut() = None);
    }

    /// Shows a grey bar at the top of the screen for a moment, over whatever is there, and takes it away.
    #[test]
    #[ignore = "shows something on the screen"]
    fn live_a_picture_is_shown_over_everything() {
        let desk = Desk::new(|_| {}).expect("a thread");
        let screen = screen().expect("a screen");
        let size = (240, 40);
        for step in 0..60_u8 {
            let alpha = 200_u8.min(step.saturating_mul(8));
            let grey = (90 * u32::from(alpha) / 255) as u8;
            let pixels = [grey, grey, grey, alpha].repeat((size.0 * size.1) as usize);
            let at = (screen.at.0 + (screen.size.0 - 240) / 2, screen.at.1 + 20);
            desk.show(Some(Picture { size, pixels, at }));
            thread::sleep(Duration::from_millis(16));
        }
        desk.show(None);
    }

    /// Puts something on the clipboard in passing and finds what was there again.
    #[test]
    #[ignore = "works with the user's clipboard"]
    fn live_the_clipboard_is_as_it_was() {
        let clipboard = Clipboard::open().expect("the clipboard");
        let before = clipboard.all().expect("not too much");
        clipboard.clear(true);
        assert!(clipboard.write("in passing\nover two lines"));
        let there = clipboard.all().expect("not too much");
        let text = there.iter().find(|(format, _)| *format == CF_UNICODETEXT).expect("the text");
        assert!(text.1.starts_with(&[b'i', 0, b'n', 0]));
        clipboard.clear(!before.is_empty());
        for (format, data) in &before {
            assert!(clipboard.put(*format, data));
        }
        drop(clipboard);
        let after = Clipboard::open().expect("the clipboard").all().expect("not too much");
        for (format, data) in &before {
            assert!(after.iter().any(|(known, kept)| known == format && kept == data), "format {format} is gone");
        }
    }
}
