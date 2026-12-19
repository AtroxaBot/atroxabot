//! Words that are promised to the clipboard rather than put on it: Windows then asks for them at the
//! moment a program reads them, which tells that they were read, and by whom.
//!
//! Putting words into another program is two steps that know nothing of each other: the words go on the
//! clipboard, and Ctrl+V is pressed. With the clipboard put back after a fixed wait, a program slower than
//! the wait pastes what was there before, and one that takes no text leaves the words nowhere without a
//! word. Promised ([`make`]), they are asked for by whoever reads them ([`asked`]), and after the keys
//! ([`pressed`]) one of three things is known ([`taken`]): the program the keys went to read them
//! ([`Taken::Read`]); nobody did, so they stay on the clipboard and the user is told ([`Taken::Never`]);
//! or something else read them first, which is all a promise tells once ([`Taken::Unknown`]: a clipboard
//! manager that reads everything, a program that reads in another process than its window's). Only there
//! the fixed wait is all there is, as it was.
//!
//! The thread that promised has to answer while it waits ([`pump`]): whoever reads is held up until it
//! does. Nothing of what a program does with the clipboard is looked at beyond that it asked for the words.

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use super::{
    Area, CF_UNICODETEXT, CloseClipboard, CreateWindowExW, DefWindowProcW, DispatchMessageW, GMEM_MOVEABLE,
    GetModuleHandleW, GetWindowThreadProcessId, GlobalAlloc, GlobalFree, GlobalLock, GlobalUnlock, Handle,
    OpenClipboard, PeekMessageW, RegisterClassW, SetClipboardData, WindowClass, empty, wide,
};

/// The owner of the clipboard is asked for one thing it promised (`WM_RENDERFORMAT`).
const ASKED_FOR: u32 = 0x0305;
/// And for all of it, as it goes away (`WM_RENDERALLFORMATS`).
const ASKED_FOR_ALL: u32 = 0x0306;
/// Take a message off the queue (`PM_REMOVE`).
const TAKE: u32 = 1;
/// Anything a thread may be woken for, also what another thread asks of it (`QS_ALLINPUT`).
const ANYTHING: u32 = 0x04FF;
/// Also for what was there already (`MWMO_INPUTAVAILABLE`).
const ALSO_WAITING: u32 = 0x0004;
/// How long a program is given to finish with the clipboard after it read the words.
const GRACE: Duration = Duration::from_millis(40);
/// How much longer than the usual wait a program has to read the words before nobody is taken to.
pub const PATIENCE: Duration = Duration::from_secs(1);
/// How often it is looked whether somebody read them.
const STEP: Duration = Duration::from_millis(10);

/// `GUITHREADINFO`.
#[repr(C)]
struct KeysOf {
    size: u32,
    flags: u32,
    active: Handle,
    focus: Handle,
    capture: Handle,
    menu_owner: Handle,
    moving: Handle,
    caret: Handle,
    caret_area: Area,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetOpenClipboardWindow() -> Handle;
    fn GetClipboardOwner() -> Handle;
    fn MsgWaitForMultipleObjectsEx(count: u32, handles: *const Handle, wait: u32, wake: u32, flags: u32) -> u32;
    fn GetGUIThreadInfo(thread: u32, info: *mut KeysOf) -> i32;
    fn FindWindowExW(parent: Handle, after: Handle, class: *const u16, name: *const u16) -> Handle;
}

/// Who read what was promised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// The program the keys went to, after they did.
    Program,
    /// Something else, or that program before the keys: it reads whatever comes by.
    Other,
}

/// What became of what was promised, once the keys that paste were pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// The program the keys went to read it.
    Read,
    /// Something read it, and it cannot be told whether the program did after that.
    Unknown,
    /// Nobody read it.
    Never,
}

/// What this thread promised.
struct Promised {
    /// The words, as the clipboard takes them.
    text: Vec<u16>,
    /// The programs the keys go to.
    programs: Vec<u32>,
    /// When the keys were pressed.
    pressed: Option<Instant>,
    /// Who read it first, and when: nobody is asked twice.
    read: Option<(Instant, Reader)>,
}

thread_local! {
    static PROMISED: RefCell<Option<Promised>> = const { RefCell::new(None) };
}

/// A window of this thread's that is never shown, to own what is put on the clipboard and to be asked for
/// what was promised. Nothing when Windows makes none.
pub fn window() -> Handle {
    let class = wide("AtroxaBotClipboard");
    // SAFETY: the name outlives the calls, the procedure lives as long as the program, and a class that is
    // registered already only fails the registration. The window is this thread's and only takes messages.
    unsafe {
        let (no, instance, only_messages) = (null_mut(), GetModuleHandleW(null()), (-3_isize) as Handle);
        let described = WindowClass {
            style: 0,
            procedure: asked,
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
        CreateWindowExW(0, class.as_ptr(), null(), 0, 0, 0, 0, 0, only_messages, no, instance, no)
    }
}

/// What the window is told: that somebody reads what was promised, or that the window goes away with a
/// promise not kept.
unsafe extern "system" fn asked(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize {
    match message {
        ASKED_FOR if wparam == CF_UNICODETEXT as usize => {
            // SAFETY: plain calls; the one who reads has the clipboard open.
            let reader = unsafe {
                let mut program = 0;
                GetWindowThreadProcessId(GetOpenClipboardWindow(), &raw mut program);
                program
            };
            let _ = PROMISED.try_with(|promised| {
                let Ok(mut promised) = promised.try_borrow_mut() else { return };
                let Some(promised) = promised.as_mut() else { return };
                // The clipboard is open, by the one who reads: the words are only handed over.
                hand_over(&promised.text);
                let theirs = promised.pressed.is_some() && promised.programs.contains(&reader);
                let reader = if theirs { Reader::Program } else { Reader::Other };
                promised.read.get_or_insert((Instant::now(), reader));
            });
            0
        }
        ASKED_FOR_ALL => {
            let _ = PROMISED.try_with(|promised| {
                let Ok(promised) = promised.try_borrow() else { return };
                let Some(promised) = promised.as_ref().filter(|promised| promised.read.is_none()) else { return };
                // SAFETY: the clipboard is opened for this window and closed again; the words are handed
                // over only while it is still this window's.
                unsafe {
                    if OpenClipboard(window) != 0 {
                        if GetClipboardOwner() == window {
                            hand_over(&promised.text);
                        }
                        CloseClipboard();
                    }
                }
            });
            0
        }
        // SAFETY: passed on as it came.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// Puts `text` on the clipboard, which is open. Returns whether it took it.
pub fn hand_over(text: &[u16]) -> bool {
    // SAFETY: the memory is made here at its size and belongs to the clipboard once it took it.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, (text.len() * 2).max(2));
        let to = if memory.is_null() { null_mut() } else { GlobalLock(memory) };
        if to.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(text.as_ptr(), to.cast::<u16>(), text.len());
        GlobalUnlock(memory);
        let taken = !SetClipboardData(CF_UNICODETEXT, memory).is_null();
        if !taken {
            GlobalFree(memory);
        }
        taken
    }
}

/// `text` is what this thread hands over when it is asked for what it promised; the keys will go to
/// `programs`.
pub fn make(text: Vec<u16>, programs: Vec<u32>) {
    PROMISED.with(|promised| *promised.borrow_mut() = Some(Promised { text, programs, pressed: None, read: None }));
}

/// Nothing is promised any more.
pub fn forget() {
    let _ = PROMISED.try_with(|promised| promised.try_borrow_mut().map(|mut promised| promised.take()));
}

/// The keys that paste are pressed now: who reads from here on may be the program they go to.
pub fn pressed() {
    PROMISED.with(|promised| {
        if let Some(promised) = promised.borrow_mut().as_mut() {
            promised.pressed = Some(Instant::now());
        }
    });
}

/// Whether `window` still owns what is on the clipboard: nothing was copied since it put something there.
pub fn owns(window: Handle) -> bool {
    // SAFETY: a plain call.
    !window.is_null() && unsafe { GetClipboardOwner() } == window
}

/// Answers what this thread is asked, for as long as `wait`: whoever reads what it promised is held up
/// until it does.
pub fn pump(wait: Duration) {
    let until = Instant::now() + wait;
    loop {
        let mut message = empty();
        // SAFETY: the message is ours, and the windows it may be for are this thread's.
        unsafe {
            while PeekMessageW(&raw mut message, null_mut(), 0, 0, TAKE) != 0 {
                DispatchMessageW(&raw const message);
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        let left = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
        // SAFETY: waits for nothing but this thread's own messages.
        unsafe { MsgWaitForMultipleObjectsEx(0, null(), left, ANYTHING, ALSO_WAITING) };
    }
}

/// The programs keys go to when `window` is in front: its own, the one of whatever in it has the keys,
/// and the app inside it when it is the frame the system puts around one from the Store.
pub fn programs_of(window: Handle) -> Vec<u32> {
    let mut programs = Vec::new();
    if window.is_null() {
        return programs;
    }
    let mut add = |window: Handle| {
        let mut program = 0;
        // SAFETY: a plain call, also for a window that is none.
        unsafe { GetWindowThreadProcessId(window, &raw mut program) };
        if program != 0 && !programs.contains(&program) {
            programs.push(program);
        }
    };
    add(window);
    // SAFETY: what is written to is ours, with its true size; the name outlives the call.
    unsafe {
        let mut keys: KeysOf = std::mem::zeroed();
        keys.size = size_of::<KeysOf>() as u32;
        if GetGUIThreadInfo(GetWindowThreadProcessId(window, null_mut()), &raw mut keys) != 0 {
            add(keys.focus);
        }
        let inside = wide("Windows.UI.Core.CoreWindow");
        add(FindWindowExW(window, null_mut(), inside.as_ptr(), null()));
    }
    programs
}

/// What became of what was promised, given who `read` it how long ago, how long `since` the keys were
/// pressed, and whether somebody `holds` the clipboard open right now; nothing while that is still to be
/// seen. `usual` is the wait there was before anything could be known, which stays the least: a window
/// onto another computer reads when the clipboard changes, and pastes later.
fn settled(read: Option<(Duration, Reader)>, since: Duration, holds: bool, usual: Duration) -> Option<Taken> {
    let patient = since >= usual + PATIENCE;
    match read {
        Some((ago, Reader::Program)) => (since >= usual && ago >= GRACE && (!holds || patient)).then_some(Taken::Read),
        Some((_, Reader::Other)) => (since >= usual).then_some(Taken::Unknown),
        None => patient.then_some(Taken::Never),
    }
}

/// Waits to see what becomes of what was promised, after [`pressed`]: for `usual` at least, and for
/// [`PATIENCE`] more at most.
pub fn taken(usual: Duration) -> Taken {
    let start = Instant::now();
    loop {
        pump(STEP);
        let (pressed, read) = PROMISED.with(|promised| {
            let promised = promised.borrow();
            let promised = promised.as_ref();
            (promised.and_then(|promised| promised.pressed), promised.and_then(|promised| promised.read))
        });
        let since = pressed.unwrap_or(start).elapsed();
        // SAFETY: a plain call.
        let holds = !unsafe { GetOpenClipboardWindow() }.is_null();
        if let Some(taken) = settled(read.map(|(at, reader)| (at.elapsed(), reader)), since, holds, usual) {
            return taken;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};
    use std::thread::{self, JoinHandle};

    use super::super::{Clipboard, DestroyWindow, GetClipboardData, GetForegroundWindow, GlobalSize};
    use super::*;

    /// Thousandths of a second.
    fn ms(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    #[test]
    fn what_windows_is_handed_has_its_size() {
        assert_eq!(size_of::<KeysOf>(), 72);
    }

    #[test]
    fn the_old_clipboard_comes_back_once_the_program_has_read() {
        let usual = ms(500);
        let program = |ago| Some((ms(ago), Reader::Program));
        // Read at once: back after the usual wait, which a window onto another computer needs.
        assert_eq!(settled(program(100), ms(120), false, usual), None);
        assert_eq!(settled(program(480), ms(500), false, usual), Some(Taken::Read));
        // A slow program is waited for, and given a moment to finish.
        assert_eq!(settled(None, ms(900), false, usual), None);
        assert_eq!(settled(program(10), ms(910), false, usual), None);
        assert_eq!(settled(program(50), ms(950), true, usual), None, "it still holds the clipboard");
        assert_eq!(settled(program(50), ms(950), false, usual), Some(Taken::Read));
        assert_eq!(settled(program(700), ms(1600), true, usual), Some(Taken::Read), "not for ever");
    }

    #[test]
    fn what_nobody_read_was_not_pasted() {
        let usual = ms(500);
        assert_eq!(settled(None, ms(1499), false, usual), None);
        assert_eq!(settled(None, ms(1500), false, usual), Some(Taken::Never));
        assert_eq!(settled(None, ms(3999), false, ms(3000)), None, "another computer has longer");
    }

    #[test]
    fn what_something_else_read_first_is_as_it_always_was() {
        let usual = ms(500);
        let other = |ago| Some((ms(ago), Reader::Other));
        assert_eq!(settled(other(5), ms(10), false, usual), None);
        assert_eq!(settled(other(495), ms(500), true, usual), Some(Taken::Unknown));
    }

    #[test]
    fn the_keys_go_to_the_program_of_the_window() {
        assert!(programs_of(null_mut()).is_empty());
        let window = window();
        assert!(!window.is_null(), "a window to own the clipboard");
        assert_eq!(programs_of(window), [std::process::id()]);
        // SAFETY: made above, by this thread.
        unsafe { DestroyWindow(window) };
        // Whatever is in front as this runs has a program, and no more than three are ever named.
        // SAFETY: a plain call.
        let front = programs_of(unsafe { GetForegroundWindow() });
        assert!(front.len() <= 3, "{front:?}");
    }

    /// Another program: a window on a thread of its own, which reads the clipboard's text once `when`
    /// says so.
    fn reads(when: Receiver<()>) -> JoinHandle<Option<String>> {
        thread::spawn(move || {
            let window = window();
            when.recv().ok()?;
            // SAFETY: the clipboard is opened for a window of this thread's and closed again; what it
            // gives stays its own and is only read, at its size.
            unsafe {
                while OpenClipboard(window) == 0 {
                    thread::sleep(ms(5));
                }
                let memory = GetClipboardData(CF_UNICODETEXT);
                let units = if memory.is_null() { null_mut() } else { GlobalLock(memory) };
                let text = (!units.is_null()).then(|| {
                    let all = std::slice::from_raw_parts(units.cast::<u16>(), GlobalSize(memory) / 2);
                    String::from_utf16_lossy(all.split(|unit| *unit == 0).next().unwrap_or_default())
                });
                if !units.is_null() {
                    GlobalUnlock(memory);
                }
                CloseClipboard();
                DestroyWindow(window);
                text
            }
        })
    }

    /// Promises words to the real clipboard and has them read, after the keys, before them and not at
    /// all. What was on the clipboard is put back.
    #[test]
    #[ignore = "works with the clipboard, which is put back"]
    fn live_a_promise_tells_who_read_it() {
        let mut clipboard = Clipboard::open().expect("the clipboard");
        // Without everything that was there, nothing is touched.
        let Some(before) = clipboard.all() else { return };
        let me = || vec![std::process::id()];
        let promise = |clipboard: &mut Clipboard, text: &str| {
            assert!(clipboard.reopen());
            clipboard.clear(true);
            assert!(clipboard.promise(text, me()), "Windows takes a promise");
            clipboard.close();
        };

        // The program the keys went to reads, after them.
        promise(&mut clipboard, "Hello\nthere");
        let (tell, when) = channel();
        let program = reads(when);
        pressed();
        tell.send(()).expect("a program that reads");
        let start = Instant::now();
        assert_eq!(taken(ms(100)), Taken::Read);
        println!("known to be read {:?} after the keys", start.elapsed());
        assert_eq!(program.join().expect("it read").as_deref(), Some("Hello\r\nthere"));
        assert!(clipboard.ours(), "nothing was copied since");

        // Something reads before the keys: it reads everything, and says nothing of a paste.
        promise(&mut clipboard, "Early");
        let (tell, when) = channel();
        let other = reads(when);
        tell.send(()).expect("a program that reads");
        pump(ms(200));
        assert_eq!(other.join().expect("it read").as_deref(), Some("Early"));
        pressed();
        assert_eq!(taken(ms(100)), Taken::Unknown);

        // Nobody reads: nothing was pasted.
        promise(&mut clipboard, "Nobody");
        pressed();
        let start = Instant::now();
        assert_eq!(taken(ms(100)), Taken::Never);
        assert!(start.elapsed() >= ms(100) + PATIENCE);

        // And a promise nobody asked for is kept as its window goes.
        drop(clipboard);
        let (tell, when) = channel();
        let late = reads(when);
        tell.send(()).expect("a program that reads");
        assert_eq!(late.join().expect("it read").as_deref(), Some("Nobody"));

        let clipboard = Clipboard::open().expect("the clipboard");
        clipboard.clear(!before.is_empty());
        for (format, data) in before {
            clipboard.put(format, &data);
        }
    }

    /// Promises words and tells the text field `ATROXABOT_WINDOW` (a window's number, of another program)
    /// to paste, as Ctrl+V would: says who is taken to have read them. What was on the clipboard is put
    /// back.
    #[test]
    #[ignore = "works with the clipboard, which is put back, and with a program that runs"]
    fn live_a_program_pastes_what_was_promised() {
        /// Paste what is on the clipboard (`WM_PASTE`).
        const PASTE: u32 = 0x0302;
        #[link(name = "user32")]
        unsafe extern "system" {
            fn PostMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> i32;
        }
        let field = std::env::var("ATROXABOT_WINDOW").ok().and_then(|number| number.parse::<usize>().ok());
        let Some(field) = field.map(|field| field as Handle) else { return };
        let mut clipboard = Clipboard::open().expect("the clipboard");
        let Some(before) = clipboard.all() else { return };
        clipboard.clear(true);
        let programs = programs_of(field);
        assert!(clipboard.promise("promised", programs.clone()));
        clipboard.close();
        pressed();
        // SAFETY: a message of the system's own, for a window that may be gone.
        unsafe { PostMessageW(field, PASTE, 0, 0) };
        let start = Instant::now();
        let taken = taken(ms(100));
        println!("{taken:?} after {:?}, by one of {programs:?}; this is {}", start.elapsed(), std::process::id());
        assert!(clipboard.reopen());
        clipboard.clear(!before.is_empty());
        for (format, data) in before {
            clipboard.put(format, &data);
        }
    }

    #[test]
    fn waiting_answers_and_ends_in_time() {
        let start = Instant::now();
        pump(ms(30));
        let took = start.elapsed();
        assert!(took >= ms(30) && took < ms(500), "{took:?}");
    }
}
