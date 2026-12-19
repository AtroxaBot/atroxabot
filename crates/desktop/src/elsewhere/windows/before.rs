//! What stands before the cursor in the program the user types in, asked of that program the way a screen
//! reader asks: through Windows' UI Automation.
//!
//! Only the few characters before the cursor (or before what is marked there) are read ([`FEW`]), to know
//! whether a space belongs between them and the words, and whether a sentence goes on there. They are not
//! kept, logged or told to anyone, and a field that is typed blind is not read at all. Nobody has to allow
//! this, and a program that runs as administrator does not answer one that does not.
//!
//! A plain text field of Windows' own tells UI Automation what it holds but not where its cursor is. It
//! says that in answer to the messages it has always answered ([`plain`]), which hand over the line the
//! cursor is in: the characters are taken from it and the line is dropped.
//!
//! A terminal is not asked ([`known`]). Its cursor is where the program that runs in it left it, which is
//! not always where the user types.
//!
//! The interfaces are COM's and are called by hand through their tables of methods. A place in a table is
//! its place in `UIAutomationClient.h`, after the three every COM object begins with.

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};

use atroxabot_core::speech::Before;

use super::{GetForegroundWindow, class_of};

/// How many characters before the cursor are read: enough to see a sentence end behind a space, a quote
/// and a bracket.
const FEW: usize = 8;
/// The most of a text that is taken to find them in, in UTF-16 units.
const MOST: i32 = 32;
/// Calls from any thread, as nothing here has a window (`COINIT_MULTITHREADED`).
const ANY_THREAD: u32 = 0;
/// An object that lives in this process (`CLSCTX_INPROC_SERVER`).
const IN_PROCESS: u32 = 1;
/// The text of an element (`UIA_TextPatternId`).
const TEXT: i32 = 10014;
/// Where a stretch of text starts (`TextPatternRangeEndpoint_Start`).
const START: i32 = 0;
/// Where it ends (`TextPatternRangeEndpoint_End`).
const END: i32 = 1;
/// One character (`TextUnit_Character`).
const CHARACTER: i32 = 0;
/// What a plain field is asked: where what is marked starts and ends (`EM_GETSEL`).
const MARKED: u32 = 0x00B0;
/// Where a line starts (`EM_LINEINDEX`).
const LINE_START: u32 = 0x00BB;
/// How long the line of a character is (`EM_LINELENGTH`).
const LINE_LENGTH: u32 = 0x00C1;
/// A line's text (`EM_GETLINE`).
const LINE: u32 = 0x00C4;
/// Which line a character is in (`EM_LINEFROMCHAR`).
const LINE_OF: u32 = 0x00C9;
/// The character it shows for every one typed, if it is typed blind (`EM_GETPASSWORDCHAR`).
const DOT: u32 = 0x00D2;
/// A program that hangs is not waited for (`SMTO_ABORTIFHUNG`).
const NOT_ONE_THAT_HANGS: u32 = 0x0002;
/// How long a plain field has for one answer, in thousandths of a second.
const ANSWER: u32 = 100;
/// The longest line that is taken to look in, in UTF-16 units.
const LONGEST: usize = 8_192;
/// The windows of terminals: Windows Terminal, the console, and those of another world.
const TERMINALS: [&str; 5] =
    ["CASCADIA_HOSTING_WINDOW_CLASS", "ConsoleWindowClass", "VirtualConsoleClass", "mintty", "PuTTY"];

/// A name COM knows a class or an interface by.
#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

/// The class that asks programs what they show (`CLSID_CUIAutomation`).
static AUTOMATION: Guid = Guid(0xff48_dba4, 0x60ef, 0x4201, [0xaa, 0x87, 0x54, 0x10, 0x3e, 0xef, 0x59, 0x4e]);
/// What it is asked through (`IID_IUIAutomation`).
static ASKS: Guid = Guid(0x30cb_e57d, 0xd9d0, 0x452a, [0xab, 0x13, 0x7a, 0xc5, 0xac, 0x48, 0x25, 0xee]);
/// What an element's text is asked through (`IID_IUIAutomationTextPattern`).
static READS: Guid = Guid(0x32eb_a289, 0x3583, 0x42c9, [0x9c, 0x59, 0x3b, 0x6d, 0x9a, 0x1e, 0x9b, 0x6a]);

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, how: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: *mut c_void,
        context: u32,
        interface: *const Guid,
        object: *mut *mut c_void,
    ) -> i32;
}

#[link(name = "oleaut32")]
unsafe extern "system" {
    fn SysStringLen(text: *const u16) -> u32;
    fn SysFreeString(text: *mut u16);
}

#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindowUnicode(window: Raw) -> i32;
    fn SendMessageTimeoutW(
        window: Raw,
        message: u32,
        wparam: usize,
        lparam: isize,
        how: u32,
        wait: u32,
        answer: *mut usize,
    ) -> isize;
}

/// A COM object, or a window, as it is handed around.
type Raw = *mut c_void;
/// A method that only hands out an object.
type Hands = unsafe extern "system" fn(Raw, *mut Raw) -> i32;
/// A method that only tells a number, or yes or no.
type Tells = unsafe extern "system" fn(Raw, *mut i32) -> i32;
/// `IUnknown::Release`.
type Release = unsafe extern "system" fn(Raw) -> u32;
/// `IUIAutomation::ElementFromHandle`.
#[cfg(test)]
type OfWindow = unsafe extern "system" fn(Raw, Raw, *mut Raw) -> i32;
/// `IUIAutomationElement::GetCurrentPatternAs`.
type PatternAs = unsafe extern "system" fn(Raw, i32, *const Guid, *mut Raw) -> i32;
/// `IUIAutomationTextRangeArray::GetElement`.
type Nth = unsafe extern "system" fn(Raw, i32, *mut Raw) -> i32;
/// `IUIAutomationTextRange::CompareEndpoints`.
type Compare = unsafe extern "system" fn(Raw, i32, Raw, i32, *mut i32) -> i32;
/// `IUIAutomationTextRange::MoveEndpointByRange`.
type ToRange = unsafe extern "system" fn(Raw, i32, Raw, i32) -> i32;
/// `IUIAutomationTextRange::MoveEndpointByUnit`.
type ByUnit = unsafe extern "system" fn(Raw, i32, i32, i32, *mut i32) -> i32;
/// `IUIAutomationTextRange::GetText`.
type GetText = unsafe extern "system" fn(Raw, i32, *mut *mut u16) -> i32;

/// A COM object, let go of when this is dropped.
struct Com(NonNull<c_void>);

impl Com {
    /// What a call that hands out an object gave: the object, if it succeeded and there is one.
    fn got(result: i32, object: Raw) -> Option<Self> {
        NonNull::new(object).filter(|_| result >= 0).map(Self)
    }

    /// The object as its methods take it.
    fn raw(&self) -> Raw {
        self.0.as_ptr()
    }

    /// The method at `place` of the object's table.
    ///
    /// # Safety
    /// `F` has to be the method that the object's interface has at `place`.
    unsafe fn method<F: Copy>(&self, place: usize) -> F {
        debug_assert_eq!(size_of::<F>(), size_of::<Raw>(), "a method is a pointer");
        // SAFETY: a COM object begins with the pointer to its table, which holds a method at every place
        // its interface names; the caller says which one this is.
        unsafe {
            let table = *self.0.as_ptr().cast::<*const Raw>();
            std::mem::transmute_copy(&*table.add(place))
        }
    }

    /// Calls the method at `place`, which only hands out an object.
    fn hands(&self, place: usize) -> Option<Self> {
        let mut object = null_mut();
        // SAFETY: only ever called with a place whose method takes nothing and gives an object.
        let result = unsafe { self.method::<Hands>(place)(self.raw(), &raw mut object) };
        Self::got(result, object)
    }

    /// Calls the method at `place`, which only tells a number.
    fn tells(&self, place: usize) -> Option<i32> {
        let mut number = 0;
        // SAFETY: only ever called with a place whose method takes nothing and gives a number.
        let result = unsafe { self.method::<Tells>(place)(self.raw(), &raw mut number) };
        (result >= 0).then_some(number)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: the third method of every COM object, for the count this holds.
        unsafe { self.method::<Release>(2)(self.raw()) };
    }
}

/// What is known of the program in front without asking it anything: that it is a terminal.
pub fn known() -> Option<Before> {
    // SAFETY: a plain call.
    let front = class_of(unsafe { GetForegroundWindow() });
    TERMINALS.contains(&front.as_str()).then_some(Before::Prompt)
}

/// What stands before the cursor of the program in front, or before what is marked there. May take as
/// long as that program takes to answer: [`super::super::before`] is what does not wait for it.
pub fn stands() -> Before {
    // `GetFocusedElement`.
    known().unwrap_or_else(|| ask(|automation| automation.hands(8)))
}

/// The text `units` are, which were cut out of a longer one: without the half of a character they may
/// begin with.
fn text_of(units: &[u16]) -> String {
    let whole = match units.split_first() {
        Some((0xDC00..=0xDFFF, rest)) => rest,
        _ => units,
    };
    String::from_utf16_lossy(whole)
}

/// Asks the element `which` finds what stands before its cursor, on this thread.
fn ask(which: impl FnOnce(&Com) -> Option<Com>) -> Before {
    // SAFETY: COM is started for this thread and ended on it, after everything it handed out is let go of.
    unsafe {
        if CoInitializeEx(null_mut(), ANY_THREAD) < 0 {
            return Before::Unseen;
        }
        let mut object = null_mut();
        let result = CoCreateInstance(&raw const AUTOMATION, null_mut(), IN_PROCESS, &raw const ASKS, &raw mut object);
        let element = Com::got(result, object).and_then(|automation| which(&automation));
        let before = element.map_or(Before::Unseen, |element| read(&element));
        CoUninitialize();
        before
    }
}

/// What stands before the cursor of `element`, which is one of a program's.
fn read(element: &Com) -> Before {
    // `get_CurrentIsPassword`. What does not say whether it is typed blind is not read either.
    match element.tells(35) {
        Some(0) => {}
        Some(_) => return Before::Blind,
        None => return Before::Unseen,
    }
    let (mut object, mut window) = (null_mut(), null_mut());
    // SAFETY: `GetCurrentPatternAs` of an element, asked for the interface this goes on to use.
    let result = unsafe { element.method::<PatternAs>(14)(element.raw(), TEXT, &raw const READS, &raw mut object) };
    let Some(text) = Com::got(result, object) else {
        // SAFETY: `get_CurrentNativeWindowHandle`, which gives a window's number and no object.
        let told = unsafe { element.method::<Hands>(36)(element.raw(), &raw mut window) } >= 0;
        return if told && !window.is_null() { plain(window) } else { Before::Unseen };
    };
    // `GetSelection`, and `get_Length` of what it gave: a cursor is a stretch with nothing in it.
    let Some(marked) = text.hands(5).filter(|marked| marked.tells(3).is_some_and(|stretches| stretches > 0)) else {
        return Before::Unseen;
    };
    let mut object = null_mut();
    // SAFETY: `GetElement` of the stretches, of which there is a first.
    let result = unsafe { marked.method::<Nth>(4)(marked.raw(), 0, &raw mut object) };
    // `get_DocumentRange`: all of this element's text. In a page its text is a part of everything written
    // there, so this is where it begins.
    let (Some(stretch), Some(whole)) = (Com::got(result, object), text.hands(7)) else { return Before::Unseen };
    end_before(&stretch, &whole).map_or(Before::Unseen, Before::Stands)
}

/// The few characters just before `stretch`: none where the text, all of which is `whole`, begins there,
/// or when the program does not say.
fn end_before(stretch: &Com, whole: &Com) -> Option<String> {
    let (mut order, mut moved, mut text) = (0, 0, null_mut());
    // SAFETY: both are stretches of text, whose methods these are; what is written to is ours, and the
    // text that is handed out is read at its length and freed.
    let units = unsafe {
        let told = stretch.method::<Compare>(5)(stretch.raw(), START, whole.raw(), START, &raw mut order) >= 0;
        if !told || order <= 0 {
            return None;
        }
        // A copy that ends where this one starts, then begins a few characters sooner.
        let few = stretch.hands(3)?;
        if few.method::<ToRange>(15)(few.raw(), END, stretch.raw(), START) < 0
            || few.method::<ByUnit>(14)(few.raw(), START, CHARACTER, -(FEW as i32), &raw mut moved) < 0
            || moved == 0
            || few.method::<Compare>(5)(few.raw(), START, whole.raw(), START, &raw mut order) < 0
        {
            return None;
        }
        // In a page that may be before this element's own text begins: nothing of what stands there is
        // taken.
        if order < 0 && few.method::<ToRange>(15)(few.raw(), START, whole.raw(), START) < 0 {
            return None;
        }
        if few.method::<GetText>(12)(few.raw(), MOST, &raw mut text) < 0 || text.is_null() {
            return None;
        }
        let length = SysStringLen(text).min(MOST.unsigned_abs()) as usize;
        let units = std::slice::from_raw_parts(text, length).to_vec();
        SysFreeString(text);
        units
    };
    let text = String::from_utf16_lossy(&units);
    // A program may hand over more than it was asked for: only its end is looked at.
    let from = text.char_indices().rev().nth(FEW - 1).map_or(0, |(at, _)| at);
    Some(text[from..].to_owned()).filter(|few| !few.is_empty())
}

/// What stands before the cursor of `window`, if it is a plain text field of Windows' own or one made of
/// it: those say it in answer to messages.
fn plain(window: Raw) -> Before {
    let class = class_of(window).to_lowercase();
    // Windows' own, .NET's and Delphi's names for them. Nothing else is sent these messages: to a window
    // that is no field they mean something else, or nothing.
    let field =
        matches!(class.as_str(), "edit" | "tedit" | "tmemo") || class.contains(".edit.") || class.contains("richedit");
    // One that counts in bytes would tell places that are not those of the text it hands over.
    // SAFETY: a plain call.
    if !field || unsafe { IsWindowUnicode(window) } == 0 {
        return Before::Unseen;
    }
    let ask = |message: u32, wparam: usize, lparam: isize| {
        let mut answer = 0;
        // SAFETY: messages of the system's own, which it carries to the other program with what they point
        // to, and that is ours for as long as the call takes.
        let answered = unsafe {
            SendMessageTimeoutW(window, message, wparam, lparam, NOT_ONE_THAT_HANGS, ANSWER, &raw mut answer)
        };
        (answered != 0).then_some(answer)
    };
    let stands = || {
        if ask(DOT, 0, 0)? != 0 {
            return Some(Before::Blind);
        }
        let (mut from, mut to) = (0_u32, 0_u32);
        ask(MARKED, (&raw mut from) as usize, (&raw mut to) as isize)?;
        let place = from as usize;
        // The line the cursor is in, up to the cursor.
        let number = ask(LINE_OF, place, 0)?;
        let (start, length) = (ask(LINE_START, number, 0)?, ask(LINE_LENGTH, place, 0)?);
        let at = place.checked_sub(start).filter(|at| *at <= length && length <= LONGEST)?;
        // Before the first of a line stands the end of the line above it, and before the first line nothing.
        if at == 0 {
            return Some(if number > 0 { Before::Stands("\n".to_owned()) } else { Before::Unseen });
        }
        // The field is told how much room there is in the first unit of the room itself.
        let mut line = vec![0_u16; length + 2];
        line[0] = u16::try_from(length + 1).ok()?;
        let copied = ask(LINE, number, line.as_mut_ptr() as isize)?;
        let few = line.get(at.saturating_sub(FEW)..at).filter(|_| copied >= at)?;
        Some(Before::Stands(text_of(few)))
    };
    stands().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::sync::{Mutex, PoisonError};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use super::super::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetCurrentThreadId, GetMessageW, PostThreadMessageW, WM_QUIT,
        WS_POPUP, empty, wide,
    };
    use super::*;

    /// The cursor goes from here to there (`EM_SETSEL`).
    const MARK: u32 = 0x00B1;
    /// A field of several lines (`ES_MULTILINE`).
    const LINES: u32 = 0x0004;
    /// A field that shows dots (`ES_PASSWORD`).
    const DOTS: u32 = 0x0020;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendMessageW(window: Raw, message: u32, wparam: usize, lparam: isize) -> isize;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> Raw;
    }

    #[link(name = "oleaut32")]
    unsafe extern "system" {
        fn SysAllocString(text: *const u16) -> *mut u16;
    }

    /// One asks at a time, as in the app ([`super::super::super::before`]): what asks is started and ended
    /// with every question, and is not made for two that do so at once.
    static ONE: Mutex<()> = Mutex::new(());

    /// A value a property is compared with: `VARIANT`.
    #[repr(C)]
    struct Variant(u16, [u16; 3], [u64; 2]);

    /// `IUIAutomation::CreatePropertyCondition`.
    type Condition = unsafe extern "system" fn(Raw, i32, Variant, *mut Raw) -> i32;
    /// `IUIAutomationElement::FindFirst`.
    type Find = unsafe extern "system" fn(Raw, i32, Raw, *mut Raw) -> i32;
    /// `IUIAutomationElement::get_CurrentName`.
    type Name = unsafe extern "system" fn(Raw, *mut *mut u16) -> i32;

    /// The element that is `window`.
    fn of_window(automation: &Com, window: Raw) -> Option<Com> {
        let mut object = null_mut();
        // SAFETY: `ElementFromHandle` of the one that asks, for the number of a window.
        let result = unsafe { automation.method::<OfWindow>(6)(automation.raw(), window, &raw mut object) };
        Com::got(result, object)
    }

    /// A text field of the system's own, as a program has one: on a thread of its own that answers for it.
    /// It is never shown.
    struct Field {
        window: usize,
        thread: u32,
        runs: Option<JoinHandle<()>>,
    }

    impl Field {
        /// One of `class` with `text` in it and the cursor from `marked.0` to `marked.1`.
        fn new(class: &'static str, style: u32, text: &'static str, marked: (usize, isize)) -> Self {
            let (tell, told) = channel();
            let runs = thread::spawn(move || {
                let (class, text, no) = (wide(class), wide(text), null_mut());
                // SAFETY: a window of a class of the system's, for this thread, which answers for it until
                // it is told to stop.
                unsafe {
                    let window = CreateWindowExW(
                        0,
                        class.as_ptr(),
                        text.as_ptr(),
                        WS_POPUP | style,
                        0,
                        0,
                        300,
                        80,
                        no,
                        no,
                        no,
                        no,
                    );
                    SendMessageW(window, MARK, marked.0, marked.1);
                    let _ = tell.send((window as usize, GetCurrentThreadId()));
                    let mut message = empty();
                    while GetMessageW(&raw mut message, null_mut(), 0, 0) > 0 {
                        DispatchMessageW(&raw const message);
                    }
                    DestroyWindow(window);
                }
            });
            let (window, thread) = told.recv().expect("a field");
            assert_ne!(window, 0, "the system has a field of class {class}");
            Self { window, thread, runs: Some(runs) }
        }

        /// What it says stands before its cursor.
        fn says(&self) -> Before {
            let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
            ask(|automation| of_window(automation, self.window as Raw))
        }
    }

    impl Drop for Field {
        fn drop(&mut self) {
            // SAFETY: a plain call.
            unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
            if let Some(runs) = self.runs.take() {
                let _ = runs.join();
            }
        }
    }

    /// These characters stand there.
    fn few(text: &str) -> Before {
        Before::Stands(text.to_owned())
    }

    #[test]
    fn a_plain_field_says_what_stands_before_its_cursor() {
        let says = |text, marked| Field::new("EDIT", LINES, text, marked).says();
        assert_eq!(says("Hello there", (5, 5)), few("Hello"));
        assert_eq!(says("Hello there", (6, 6)), few("Hello "));
        assert_eq!(says("Hello there", (11, 11)), few("lo there"), "a few characters, and no more");
        assert_eq!(says("Hello there", (0, 0)), Before::Unseen, "nothing stands before the first");
        assert_eq!(says("", (0, 0)), Before::Unseen);
        // What is marked goes when words are put there: it is what stands before it that counts.
        assert_eq!(says("Hello there.", (5, 11)), few("Hello"));
        // More than one unit of UTF-16 is still one character, and half of one is none.
        assert_eq!(says("a😀b", (3, 3)), few("a😀"));
        assert_eq!(says("😀a😀😀😀", (9, 9)), few("a😀😀😀"));
        // Before the first word of a line stands the end of the line above, and nothing of that line.
        assert_eq!(says("one\r\ntwo", (5, 5)), few("\n"));
        assert_eq!(says("one\r\ntwo", (6, 6)), few("t"));
    }

    #[test]
    fn text_that_was_cut_begins_with_a_whole_character() {
        let units: Vec<u16> = "😀a".encode_utf16().collect();
        assert_eq!((text_of(&units), text_of(&units[1..]), text_of(&[])), ("😀a".into(), "a".into(), String::new()));
    }

    #[test]
    fn a_field_that_tells_of_its_text_says_it_too() {
        let library = wide("msftedit.dll");
        // SAFETY: a library of the system's, which has the class.
        assert!(!unsafe { LoadLibraryW(library.as_ptr()) }.is_null());
        let says = |text, marked| Field::new("RICHEDIT50W", LINES, text, marked).says();
        assert_eq!(says("Hello there", (5, 5)), few("Hello"));
        assert_eq!(says("Hello there", (11, 11)), few("lo there"));
        assert_eq!(says("Hello there", (0, 0)), Before::Unseen);
        assert_eq!(says("Hello there.", (5, 11)), few("Hello"));
        assert_eq!(says("a😀b", (3, 3)), few("a😀"));
        assert!(matches!(says("one\rtwo", (4, 4)), Before::Stands(end) if end.ends_with(char::is_whitespace)));
    }

    #[test]
    fn what_is_typed_blind_is_not_read() {
        assert_eq!(Field::new("EDIT", DOTS, "hunter2", (3, 3)).says(), Before::Blind);
    }

    #[test]
    fn what_has_no_text_does_not_say() {
        assert_eq!(Field::new("BUTTON", 0, "Press", (0, 0)).says(), Before::Unseen);
        assert_eq!(plain(null_mut()), Before::Unseen, "no window at all");
    }

    #[test]
    fn asking_the_program_in_front_does_not_take_long() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let start = Instant::now();
        // Whatever is in front as this runs: only that it answers one way or the other, and in time.
        let _ = super::super::super::before();
        assert!(start.elapsed() < Duration::from_millis(600));
    }

    /// Asks a program that runs what stands before its cursor and says how long it took, twice: a first
    /// answer may take longer, and a browser tells of a page only once it was asked. `ATROXABOT_WINDOW` is
    /// the number of a window to ask: what in it has the name `ATROXABOT_NAMED`, or has the keys, or else
    /// the window itself. Without it, the program in front is asked after three seconds, as when words
    /// are put there.
    #[test]
    #[ignore = "asks a program that runs"]
    fn live_what_a_program_says() {
        let window = std::env::var("ATROXABOT_WINDOW").ok().and_then(|number| number.parse::<usize>().ok());
        let Some(window) = window else {
            thread::sleep(Duration::from_secs(3));
            for _ in 0..2 {
                let start = Instant::now();
                println!("{:?} in {:?} (what is in front)", stands(), start.elapsed());
            }
            return;
        };
        let inside = |automation: &Com, id: i32, value: Variant| {
            let (top, mut condition, mut found) = (of_window(automation, window as Raw)?, null_mut(), null_mut());
            // SAFETY: `CreatePropertyCondition` and `FindFirst`, which looks in all of the window (7).
            unsafe {
                let result = automation.method::<Condition>(23)(automation.raw(), id, value, &raw mut condition);
                let condition = Com::got(result, condition)?;
                let result = top.method::<Find>(5)(top.raw(), 7, condition.raw(), &raw mut found);
                Com::got(result, found)
            }
        };
        for _ in 0..2 {
            let (start, mut how) = (Instant::now(), "is the window");
            let before = ask(|automation| {
                let name = wide(&std::env::var("ATROXABOT_NAMED").unwrap_or_default());
                // SAFETY: a text of COM's made of ours, which is not freed: the test ends.
                let named = Variant(8, [0; 3], [unsafe { SysAllocString(name.as_ptr()) } as u64, 0]);
                // `UIA_NamePropertyId` with a text (`VT_BSTR`), `UIA_HasKeyboardFocusPropertyId` with a
                // yes (`VT_BOOL`).
                let ways = [(30005, named, "has the name"), (30008, Variant(11, [0; 3], [0xFFFF, 0]), "has the keys")];
                let found = ways.into_iter().find_map(|(id, value, way)| {
                    how = way;
                    inside(automation, id, value)
                });
                let found = found.or_else(|| {
                    how = "is the window";
                    of_window(automation, window as Raw)
                })?;
                let mut name = null_mut();
                // SAFETY: `get_CurrentName`, whose text is read at its length and freed.
                unsafe {
                    found.method::<Name>(23)(found.raw(), &raw mut name);
                    if !name.is_null() {
                        let units = std::slice::from_raw_parts(name, SysStringLen(name).min(40) as usize);
                        // `get_CurrentControlType`.
                        println!("named {:?}, of kind {:?}", String::from_utf16_lossy(units), found.tells(21));
                        SysFreeString(name);
                    }
                }
                Some(found)
            });
            println!("{before:?} in {:?} (what {how})", start.elapsed());
        }
    }
}
