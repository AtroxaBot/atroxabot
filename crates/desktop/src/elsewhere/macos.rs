//! macOS: Carbon's hot keys for the keys, a window without a frame for the picture, and Cmd+V for the words.
//! The windows and the pasteboard are asked through the typed `objc2` crates; the few calls of Carbon, Quartz
//! and Accessibility are declared by hand.
//!
//! The system watches the keys itself and calls on the main thread, where the [`Desk`] lives with its window:
//! it has no thread of its own. Only the keys that were asked for are ever told of, so nobody has to allow
//! that. Typing Cmd+V into another program is what the user has to allow (Accessibility); without it the
//! words are copied, and they are told so.
//!
//! A place on the desktop is told in pixels of the screen that was asked about ([`screen`]), counted from
//! the top of the main screen down: the system itself counts in points, from its bottom up.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use atroxabot_core::speech::{Before, Speech, placed};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSImage, NSImageView, NSPasteboard, NSPasteboardItem, NSPasteboardTypeString,
    NSPasteboardWriting, NSScreen, NSStatusWindowLevel, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::CFData;
use objc2_core_graphics::{CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage};
use objc2_foundation::{NSArray, NSData, NSPoint, NSRect, NSSize, NSString};
use winit::keyboard::KeyCode;
use winit::platform::scancode::PhysicalKeyExtScancode;

use super::chord::{Chord, Mods, Pressed};
use super::{Pasted, Picture, Screen};
use crate::log;

pub mod before;

/// What Carbon calls for a hot key: `EventHandlerUPP`.
type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

/// `kEventClassKeyboard` ("keyb").
const KEYBOARD: u32 = 0x6B65_7962;
/// `kEventHotKeyPressed`.
const PRESSED: u32 = 5;
/// `kEventHotKeyReleased`.
const RELEASED: u32 = 6;
/// `kEventParamDirectObject` ("----"): for these events the hot key's id.
const DIRECT_OBJECT: u32 = 0x2D2D_2D2D;
/// `typeEventHotKeyID` ("hkid").
const HOT_KEY_ID: u32 = 0x686B_6964;
/// `eventNotHandledErr`: the event is somebody else's.
const NOT_OURS: i32 = -9874;
/// What the app's hot keys are signed with ("Atro").
const OURS: u32 = 0x4174_726F;
/// Carbon's modifiers.
const CMD: u32 = 1 << 8;
const SHIFT: u32 = 1 << 9;
const OPTION: u32 = 1 << 11;
const CONTROL: u32 = 1 << 12;
/// Which of the keys a hot key is: those that dictate, those that paste again, and Esc.
const DICTATE: usize = 0;
const AGAIN: usize = 1;
const ESCAPE: usize = 2;
/// `kCGEventSourceStateCombinedSessionState`.
const SESSION: i32 = 0;
/// `kCGHIDEventTap`.
const HID_TAP: u32 = 0;
/// `kCGEventFlagMaskCommand`.
const COMMAND: u64 = 0x10_0000;
/// Shift, Ctrl and Option as `CGEventFlags`: with one of them down, Cmd+V is something else.
const HELD: u64 = 0x2_0000 | 0x4_0000 | 0x8_0000;
/// The virtual key of V.
const KEY_V: u16 = 9;
/// `kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little`: blue, green, red, alpha.
const BGRA: u32 = 2 | (2 << 12);
/// Kinds that tell whoever keeps a history of the pasteboard to leave out what only comes by
/// (nspasteboard.org).
const PASSING: [&str; 2] = ["org.nspasteboard.TransientType", "org.nspasteboard.ConcealedType"];

/// How long the user may still hold keys before the words are pasted with Cmd+V.
const LET_GO: Duration = Duration::from_millis(1_500);
/// How long a program has to take what is on the pasteboard before what was there is put back.
const TAKES: Duration = Duration::from_millis(500);
/// What is on the pasteboard is put back only up to this many bytes.
const LARGEST: usize = 64 * 1024 * 1024;

/// What the user is told when the words could only be copied.
const PRESS: &str = "Copied: press Cmd+V.";
const ALLOW: &str =
    "Copied: press Cmd+V. To have it typed for you, allow AtroxaBot under Privacy & Security, Accessibility.";

/// `EventTypeSpec`.
#[repr(C)]
struct EventKind {
    class: u32,
    kind: u32,
}

/// `EventHotKeyID`.
#[repr(C)]
#[derive(Clone, Copy)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        count: usize,
        kinds: *const EventKind,
        data: *mut c_void,
        installed: *mut *mut c_void,
    ) -> i32;
    fn RemoveEventHandler(handler: *mut c_void) -> i32;
    fn RegisterEventHotKey(
        key: u32,
        modifiers: u32,
        id: HotKeyId,
        target: *mut c_void,
        options: u32,
        registered: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hot_key: *mut c_void) -> i32;
    fn GetEventKind(event: *mut c_void) -> u32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        kind: u32,
        actual_kind: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventCreateKeyboardEvent(source: *mut c_void, key: u16, down: bool) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

thread_local! {
    /// How many pixels a point is on the screen last asked about: places on the desktop are told in those.
    /// Nothing before any was asked about.
    static ASKED: Cell<f64> = const { Cell::new(0.0) };
}

/// Carbon's word for `mods`.
fn carbon(mods: Mods) -> u32 {
    [(mods.meta, CMD), (mods.shift, SHIFT), (mods.alt, OPTION), (mods.ctrl, CONTROL)]
        .into_iter()
        .filter(|(held, _)| *held)
        .fold(0, |all, (_, bit)| all | bit)
}

/// The virtual key of `chord`'s key, where it has one that is no modifier: only such a key is a hot key.
fn key_of(chord: Chord) -> Option<u32> {
    chord.key.filter(|key| Mods::default().with(*key, true) == Mods::default())?.to_scancode()
}

/// What the hot key `which` tells the app when it goes down or up.
fn said(which: usize, kind: u32) -> Option<Pressed> {
    match (which, kind) {
        (DICTATE, PRESSED) => Some(Pressed::Down),
        (DICTATE, RELEASED) => Some(Pressed::Up),
        (AGAIN, PRESSED) => Some(Pressed::Again),
        (ESCAPE, PRESSED) => Some(Pressed::Escape),
        _ => None,
    }
}

/// What the handler works with.
struct Heard {
    tell: Box<dyn Fn(Pressed)>,
}

/// Called by the system, on the main thread, when one of the keys goes down or up.
unsafe extern "C" fn on_hot_key(_next: *mut c_void, event: *mut c_void, heard: *mut c_void) -> i32 {
    let mut named = HotKeyId { signature: 0, id: 0 };
    // SAFETY: the event is the system's for the length of the call, and what is written to is ours, at its
    // true size.
    let (status, kind) = unsafe {
        let (no, size) = (null_mut(), size_of::<HotKeyId>());
        let status = GetEventParameter(event, DIRECT_OBJECT, HOT_KEY_ID, no, size, null_mut(), (&raw mut named).cast());
        (status, GetEventKind(event))
    };
    if status != 0 || named.signature != OURS || heard.is_null() {
        return NOT_OURS;
    }
    if let Some(pressed) = said(named.id as usize, kind) {
        // SAFETY: the `Heard` of the desk that installed this, which lives until the handler is removed.
        let heard = unsafe { &*heard.cast::<Heard>() };
        (heard.tell)(pressed);
    }
    0
}

/// Keys the system is asked to watch for.
#[derive(Clone, Copy)]
struct HotKey {
    /// The keys; none while there is nothing to watch for.
    chord: Option<Chord>,
    /// As the system knows them; null while it does not watch for them.
    taken: *mut c_void,
}

impl HotKey {
    const NONE: Self = Self { chord: None, taken: null_mut() };

    /// Has nothing watched for any more.
    fn let_go(&mut self) {
        let taken = std::mem::replace(&mut self.taken, null_mut());
        if !taken.is_null() {
            // SAFETY: registered by `take` and not let go of since.
            unsafe { UnregisterEventHotKey(taken) };
        }
        self.chord = None;
    }

    /// Has the system watch for `chord`, as the keys `which`.
    fn take(&mut self, which: usize, chord: Chord) {
        self.chord = Some(chord);
        let Some(key) = key_of(chord) else { return };
        let named = HotKeyId { signature: OURS, id: which as u32 };
        // SAFETY: plain values, and what is written to is ours.
        let status = unsafe {
            RegisterEventHotKey(key, carbon(chord.mods), named, GetApplicationEventTarget(), 0, &raw mut self.taken)
        };
        if status != 0 {
            self.taken = null_mut();
            log::error(format!("the system does not watch for {}: error {status}", chord.text()));
        }
    }
}

/// The keys the system watches for and the picture over every window, both on the main thread. Dropping it
/// takes both away.
pub struct Desk {
    /// This is the main thread: the only one the system calls on, and the only one a window lives on.
    mtm: MainThreadMarker,
    /// What the handler tells the app with: ours, and freed once the handler is removed.
    heard: *mut Heard,
    /// The handler, as the system knows it.
    handler: *mut c_void,
    /// The keys to watch for: those that dictate, those that paste again, and Esc.
    wanted: Cell<[Option<Chord>; 3]>,
    /// The same, as the system was asked for them.
    keys: RefCell<[HotKey; 3]>,
    /// The user chooses their keys.
    choosing: Cell<bool>,
    pill: RefCell<Option<Pill>>,
}

impl Desk {
    /// Starts it. `tell` hears what the user presses.
    pub fn new(tell: impl Fn(Pressed) + Send + 'static) -> Result<Self, String> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Err("The keys can only be watched from the main thread.".to_owned());
        };
        let kinds = [EventKind { class: KEYBOARD, kind: PRESSED }, EventKind { class: KEYBOARD, kind: RELEASED }];
        let heard = Box::into_raw(Box::new(Heard { tell: Box::new(tell) }));
        let mut handler = null_mut();
        // SAFETY: the kinds outlive the call, the procedure lives as long as the program, and `heard` until
        // the handler is removed.
        let status = unsafe {
            let target = GetApplicationEventTarget();
            InstallEventHandler(target, on_hot_key, kinds.len(), kinds.as_ptr(), heard.cast(), &raw mut handler)
        };
        if status != 0 {
            // SAFETY: made above, and the system did not take it.
            drop(unsafe { Box::from_raw(heard) });
            return Err(format!("macOS does not let the keys be watched (error {status})."));
        }
        Ok(Self {
            mtm,
            heard,
            handler,
            wanted: Cell::new([None; 3]),
            keys: RefCell::new([HotKey::NONE; 3]),
            choosing: Cell::new(false),
            pill: RefCell::new(None),
        })
    }

    /// Has the system watch for what is wanted, and for nothing while keys are being chosen.
    fn settle(&self) {
        let wanted = if self.choosing.get() { [None; 3] } else { self.wanted.get() };
        let mut keys = self.keys.borrow_mut();
        // What changes is let go of before anything is taken: two may have changed places.
        for (key, chord) in keys.iter_mut().zip(wanted) {
            if key.chord != chord {
                key.let_go();
            }
        }
        for (which, (key, chord)) in keys.iter_mut().zip(wanted).enumerate() {
            if let Some(chord) = chord.filter(|_| key.chord.is_none()) {
                key.take(which, chord);
            }
        }
    }

    /// The keys to watch for.
    pub fn keys(&self, dictate: Option<Chord>, again: Option<Chord>) {
        let escape = self.wanted.get()[ESCAPE];
        // The same keys twice are those that dictate.
        self.wanted.set([dictate, again.filter(|again| Some(*again) != dictate), escape]);
        self.settle();
    }

    /// Whether Esc is taken too.
    pub fn take_escape(&self, on: bool) {
        let mut wanted = self.wanted.get();
        wanted[ESCAPE] = on.then_some(Chord { key: Some(KeyCode::Escape), ..Chord::default() });
        self.wanted.set(wanted);
        self.settle();
    }

    /// Whether the user chooses their keys. The app's own window hears them, but none that the system
    /// watches for: meanwhile it watches for none.
    pub fn choose(&self, on: bool) {
        self.choosing.set(on);
        self.settle();
    }

    /// The picture to show; none to take it away.
    #[allow(clippy::needless_pass_by_value, reason = "the same call on every platform")]
    pub fn show(&self, picture: Option<Picture>) {
        let mut pill = self.pill.borrow_mut();
        if let Some(picture) = picture {
            pill.get_or_insert_with(|| Pill::new(self.mtm)).show(&picture, self.mtm);
        } else if let Some(pill) = pill.as_mut() {
            pill.hide();
        }
    }

    /// What keeps it from working: keys the system does not watch for.
    pub fn trouble(&self) -> Option<String> {
        let keys = self.keys.borrow();
        let missed = keys[..ESCAPE].iter().find_map(|key| key.chord.filter(|_| key.taken.is_null()))?;
        let name = missed.text();
        Some(if key_of(missed).is_some() {
            format!("Another program already uses {name}. Choose other keys.")
        } else {
            format!("{name} cannot be used on a Mac. Choose other keys.")
        })
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        for key in self.keys.get_mut() {
            key.let_go();
        }
        // SAFETY: installed by `new` and removed only here; nothing calls with `heard` after that, so it is
        // freed last.
        unsafe {
            RemoveEventHandler(self.handler);
            drop(Box::from_raw(self.heard));
        }
    }
}

/// A window that is a picture: no frame, on top of everything, and nothing to the mouse or the keyboard.
struct Pill {
    window: Retained<NSWindow>,
    view: Retained<NSImageView>,
    shown: bool,
}

impl Pill {
    fn new(mtm: MainThreadMarker) -> Self {
        let small = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let (no_frame, buffered) = (NSWindowStyleMask::Borderless, NSBackingStoreType::Buffered);
        // SAFETY: made on the main thread, and told at once not to release itself when it is closed: that
        // is `Retained`'s to do.
        let window = unsafe {
            let window =
                NSWindow::initWithContentRect_styleMask_backing_defer(mtm.alloc(), small, no_frame, buffered, false);
            window.setReleasedWhenClosed(false);
            window
        };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(false);
        window.setIgnoresMouseEvents(true);
        window.setLevel(NSStatusWindowLevel);
        // On every desktop, over a program that fills the screen, and in no list of windows.
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        // It stays while the app is hidden: the user dictates elsewhere.
        window.setCanHide(false);
        let view = NSImageView::initWithFrame(mtm.alloc(), small);
        window.setContentView(Some(&view));
        Self { window, view, shown: false }
    }

    fn show(&mut self, picture: &Picture, mtm: MainThreadMarker) {
        let Some(main) = NSScreen::screens(mtm).firstObject() else { return };
        // In the pixels of the screen last asked about; of the main one when none was.
        let scale = [ASKED.get(), main.backingScaleFactor()].into_iter().find(|scale| *scale > 0.0).unwrap_or(1.0);
        let frame = points(picture.at, picture.size, main.frame().size.height, scale);
        let Some(image) = image(picture, frame.size) else { return };
        self.view.setImage(Some(&image));
        self.window.setFrame_display(frame, true);
        if !std::mem::replace(&mut self.shown, true) {
            // To the front, without the app coming to the front with it.
            self.window.orderFrontRegardless();
        }
    }

    fn hide(&mut self) {
        if std::mem::take(&mut self.shown) {
            self.window.orderOut(None);
        }
    }
}

impl Drop for Pill {
    fn drop(&mut self) {
        self.window.close();
    }
}

/// `picture` as an image of `size` points; nothing when its pixels are not what its size says.
fn image(picture: &Picture, size: NSSize) -> Option<Retained<NSImage>> {
    let (width, height) = (picture.size.0 as usize, picture.size.1 as usize);
    let bytes = width * height * 4;
    if bytes == 0 || picture.pixels.len() != bytes {
        return None;
    }
    let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&picture.pixels)))?;
    let colours = CGColorSpace::new_device_rgb()?;
    let (format, intent) = (CGBitmapInfo(BGRA), CGColorRenderingIntent::RenderingIntentDefault);
    // SAFETY: the provider keeps a copy of exactly the bytes these numbers describe, and no decode array is
    // given.
    let image = unsafe {
        CGImage::new(width, height, 8, 32, width * 4, Some(&colours), format, Some(&provider), null(), false, intent)
    }?;
    Some(NSImage::initWithCGImage_size(NSImage::alloc(), &image, size))
}

/// `area` of the desktop, in points from the bottom of the main screen (`tall` points high) up, as pixels
/// from its top down.
fn pixels(area: NSRect, tall: f64, scale: f64) -> Screen {
    let whole = |points: f64| (points * scale).round() as i32;
    let top = tall - area.origin.y - area.size.height;
    Screen {
        at: (whole(area.origin.x), whole(top)),
        size: (whole(area.size.width), whole(area.size.height)),
        scale: scale as f32,
    }
}

/// The other way around: where a picture of `size` pixels goes whose left top corner is `at`.
fn points(at: (i32, i32), size: (u32, u32), tall: f64, scale: f64) -> NSRect {
    let (width, height) = (f64::from(size.0) / scale, f64::from(size.1) / scale);
    let (left, top) = (f64::from(at.0) / scale, f64::from(at.1) / scale);
    NSRect::new(NSPoint::new(left, tall - top - height), NSSize::new(width, height))
}

/// The screen the mouse is on. Only the main thread is told.
pub fn screen() -> Option<Screen> {
    let mtm = MainThreadMarker::new()?;
    let screens = NSScreen::screens(mtm).to_vec();
    // The main screen is the first: the desktop is measured from its corner.
    let tall = screens.first()?.frame().size.height;
    let mouse = NSEvent::mouseLocation();
    let holds = |screen: &&Retained<NSScreen>| {
        let NSRect { origin, size } = screen.frame();
        (origin.x..=origin.x + size.width).contains(&mouse.x) && (origin.y..=origin.y + size.height).contains(&mouse.y)
    };
    let on = screens.iter().find(holds).or_else(|| screens.first())?;
    let scale = on.backingScaleFactor();
    ASKED.set(scale);
    Some(pixels(on.visibleFrame(), tall, scale))
}

/// What one item of the pasteboard holds: each kind with its data.
type Item = Vec<(Retained<NSString>, Retained<NSData>)>;

/// Everything on the pasteboard. `None` when that is too much to put back.
fn all(board: &NSPasteboard) -> Option<Vec<Item>> {
    let Some(items) = board.pasteboardItems() else { return Some(Vec::new()) };
    let (mut before, mut total) = (Vec::new(), 0);
    for item in items.to_vec() {
        let mut kinds = Item::new();
        for kind in item.types().to_vec() {
            let Some(data) = item.dataForType(&kind) else { continue };
            total += data.len();
            if total > LARGEST {
                return None;
            }
            kinds.push((kind, data));
        }
        before.push(kinds);
    }
    Some(before)
}

/// Puts `text` on the pasteboard instead of what is there. `passing`: it only comes by, and is for no
/// history of the pasteboard.
fn write(board: &NSPasteboard, text: &str, passing: bool) -> bool {
    board.clearContents();
    // SAFETY: a constant of the system's, which is there as long as the program.
    let plain = unsafe { NSPasteboardTypeString };
    let written = board.setString_forType(&NSString::from_str(text), plain);
    if passing {
        let nothing = NSString::from_str("");
        for kind in PASSING {
            board.setString_forType(&nothing, &NSString::from_str(kind));
        }
    }
    written
}

/// Puts `before` on the pasteboard again.
fn put_back(board: &NSPasteboard, before: Vec<Item>) {
    board.clearContents();
    let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = before
        .into_iter()
        .filter(|kinds| !kinds.is_empty())
        .map(|kinds| {
            let item = NSPasteboardItem::new();
            for (kind, data) in &kinds {
                item.setData_forType(data, kind);
            }
            ProtocolObject::from_retained(item)
        })
        .collect();
    if !items.is_empty() {
        board.writeObjects(&NSArray::from_retained_slice(&items));
    }
}

/// Puts `text` on the pasteboard, to stay there. `why`: what the user is to know of it.
fn copy(board: &NSPasteboard, text: &str, why: &str) -> Result<Pasted, String> {
    if write(board, text, false) {
        Ok(Pasted::Copied(why.to_owned()))
    } else {
        Err("It could not be copied.".to_owned())
    }
}

/// Puts `text` where the user types; or, with no `paste` or when the app may not type, on the pasteboard.
/// Where it is typed it is fitted to what stands before it, if the program says what does
/// ([`super::before`], [`placed`]); elsewhere it is as `how` the user speaks says. Blocks for about as long
/// as the program in front takes: not for the thread that draws.
pub fn paste(text: &str, paste: bool, how: &Speech) -> Result<Pasted, String> {
    let said = text;
    // On the pasteboard nothing stands before it.
    let copied = placed(said, &Before::Unseen, how);
    let text = copied.as_str();
    // The thread this is called on has no pool of its own for what the system hands out.
    autoreleasepool(|_| {
        let board = NSPasteboard::generalPasteboard();
        if !paste {
            return copy(&board, text, "");
        }
        // SAFETY: a plain call.
        if unsafe { AXIsProcessTrusted() } == 0 {
            return copy(&board, text, ALLOW);
        }
        if !let_go() {
            return copy(&board, text, PRESS);
        }
        let before = all(&board);
        // Asked now, with the keys let go of: this is where the words will stand.
        let typed = placed(said, &super::before(), how);
        if !write(&board, &typed, true) {
            return Err("It could not be put on the clipboard.".to_owned());
        }
        let ours = board.changeCount();
        if !press(KEY_V, COMMAND) {
            return copy(&board, text, PRESS);
        }
        thread::sleep(TAKES);
        // If something was copied since, that is what belongs there now.
        if let Some(before) = before.filter(|_| board.changeCount() == ours) {
            put_back(&board, before);
        }
        Ok(Pasted::There)
    })
}

/// Presses `key` and lets go of it, with `flags` down. Returns whether both reached the system.
fn press(key: u16, flags: u64) -> bool {
    [true, false].into_iter().all(|down| {
        // SAFETY: an event of no source, which is ours until it is released.
        unsafe {
            let event = CGEventCreateKeyboardEvent(null_mut(), key, down);
            if event.is_null() {
                return false;
            }
            CGEventSetFlags(event, flags);
            CGEventPost(HID_TAP, event);
            CFRelease(event);
            true
        }
    })
}

/// Waits until the user holds no Shift, Ctrl or Option: with one, Cmd+V would be something else. Returns
/// whether.
fn let_go() -> bool {
    let start = Instant::now();
    loop {
        // SAFETY: a plain call.
        if unsafe { CGEventSourceFlagsState(SESSION) } & HELD == 0 {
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
    fn what_carbon_is_handed_has_its_size() {
        assert_eq!(size_of::<HotKeyId>(), 8);
        assert_eq!(size_of::<EventKind>(), 8);
    }

    #[test]
    fn modifiers_are_told_in_carbons_bits() {
        assert_eq!(carbon(Mods::default()), 0);
        assert_eq!(carbon(Mods { ctrl: true, ..Mods::default() }), 0x1000);
        assert_eq!(carbon(Mods { meta: true, shift: true, ..Mods::default() }), 0x300);
        assert_eq!(carbon(Mods { ctrl: true, alt: true, shift: true, meta: true }), 0x1B00);
    }

    #[test]
    fn only_a_key_that_is_no_modifier_is_a_hot_key() {
        assert_eq!(Chord::parse("Ctrl+Space").and_then(key_of), Some(0x31));
        assert_eq!(key_of(Chord { key: Some(KeyCode::Escape), ..Chord::default() }), Some(53));
        let two = Mods { ctrl: true, alt: true, ..Mods::default() };
        assert_eq!(key_of(Chord { mods: two, key: None }), None, "from a computer with Windows");
        assert_eq!(key_of(Chord { key: Some(KeyCode::ControlRight), ..Chord::default() }), None);
    }

    #[test]
    fn a_hot_key_tells_what_it_is_for() {
        assert_eq!(said(DICTATE, PRESSED), Some(Pressed::Down));
        assert_eq!(said(DICTATE, RELEASED), Some(Pressed::Up));
        assert_eq!(said(AGAIN, PRESSED), Some(Pressed::Again));
        assert_eq!(said(AGAIN, RELEASED), None, "it pastes once");
        assert_eq!(said(ESCAPE, PRESSED), Some(Pressed::Escape));
        assert_eq!(said(3, PRESSED), None);
    }

    #[test]
    fn a_place_is_counted_from_the_top_and_back() {
        let area = |x, y, width, height| NSRect::new(NSPoint::new(x, y), NSSize::new(width, height));
        // The main screen at two pixels a point, less its menu bar and its dock.
        let seen = pixels(area(0.0, 70.0, 1512.0, 880.0), 982.0, 2.0);
        assert_eq!(seen, Screen { at: (0, 64), size: (3024, 1760), scale: 2.0 });
        // A screen at the left of it and above, at one pixel a point.
        let other = pixels(area(-1920.0, 982.0, 1920.0, 1080.0), 982.0, 1.0);
        assert_eq!((other.at, other.size), ((-1920, -1080), (1920, 1080)));
        // A picture 40 pixels under the top of what is seen of the main screen.
        let frame = points((1272, seen.at.1 + 40), (480, 80), 982.0, 2.0);
        let near = |one: f64, other: f64| (one - other).abs() < 1e-9;
        assert!(near(frame.origin.x, 636.0) && near(frame.origin.y, 890.0));
        assert!(near(frame.size.width, 240.0) && near(frame.size.height, 40.0));
    }
}
