//! What stands before the cursor in the program the user types in, asked of that program the way
//! `VoiceOver` asks: through the system's Accessibility interface, which the user allowed for typing Cmd+V
//! into other programs. Without that nothing is asked.
//!
//! Only the few characters before the cursor (or before what is marked there) are read ([`FEW`]), to know
//! whether a space belongs between them and the words, and whether a sentence goes on there. They are not
//! kept, logged or told to anyone, and a field that is typed blind is not read at all. The app never asks
//! itself: what it shows belongs to the thread that draws it.
//!
//! A terminal is not asked. Its cursor is where the program that runs in it left it, which is not always
//! where the user types.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::null;

use atroxabot_core::speech::Before;

use super::{AXIsProcessTrusted, CFRelease};

/// Something of Core Foundation's or of Accessibility's, as it is handed around.
type Object = *const c_void;

/// How many units of UTF-16 before the cursor are read: enough to see a sentence end behind a space, a
/// quote and a bracket.
const FEW: usize = 8;
/// Text as UTF-8 (`kCFStringEncodingUTF8`).
const UTF8: u32 = 0x0800_0100;
/// A stretch of a text, as a value of Accessibility's (`kAXValueTypeCFRange`).
const STRETCH: u32 = 4;
/// How long a program has for one answer, in seconds.
const ANSWER: f32 = 0.25;
/// The longest path of a program that is read (`PROC_PIDPATHINFO_MAXSIZE`).
const PATH: usize = 4096;
/// The programs that are terminals, by the folder they are kept in.
const TERMINALS: [&str; 9] = [
    "/Terminal.app/",
    "/iTerm.app/",
    "/Warp.app/",
    "/kitty.app/",
    "/WezTerm.app/",
    "/Ghostty.app/",
    "/Alacritty.app/",
    "/Hyper.app/",
    "/Tabby.app/",
];

/// A stretch of a text, in units of UTF-16: `CFRange`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Stretch {
    location: isize,
    length: isize,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateSystemWide() -> Object;
    fn AXUIElementSetMessagingTimeout(element: Object, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(element: Object, attribute: Object, value: *mut Object) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: Object,
        attribute: Object,
        parameter: Object,
        value: *mut Object,
    ) -> i32;
    fn AXUIElementGetPid(element: Object, process: *mut i32) -> i32;
    fn AXValueCreate(kind: u32, value: *const c_void) -> Object;
    fn AXValueGetValue(value: Object, kind: u32, into: *mut c_void) -> u8;
    fn AXValueGetTypeID() -> usize;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(object: Object) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFStringCreateWithCString(allocator: Object, text: *const c_char, encoding: u32) -> Object;
    fn CFStringGetLength(text: Object) -> isize;
    fn CFStringGetCharacters(text: Object, stretch: Stretch, into: *mut u16);
}

// Of the system's own library, which every program has.
unsafe extern "C" {
    fn proc_pidpath(process: i32, into: *mut c_void, size: u32) -> i32;
}

/// Something that was made or copied for this, let go of when it is dropped.
struct Owned(Object);

impl Owned {
    /// What a call that makes or copies gave, if it gave something.
    fn new(object: Object) -> Option<Self> {
        // Nothing is not let go of: the system would not take that.
        (!object.is_null()).then(|| Self(object))
    }

    /// A text of the system's with `name` in it.
    fn text(name: &CStr) -> Option<Self> {
        // SAFETY: a text that ends with a zero, copied into one that is ours.
        Self::new(unsafe { CFStringCreateWithCString(null(), name.as_ptr(), UTF8) })
    }

    /// What the element this is says of itself under `name`.
    fn says(&self, name: &CStr) -> Option<Self> {
        let (name, mut value) = (Self::text(name)?, null());
        // SAFETY: an element and a text that live for the call; what is copied out is ours.
        let status = unsafe { AXUIElementCopyAttributeValue(self.0, name.0, &raw mut value) };
        Self::new(value).filter(|_| status == 0)
    }

    /// The end of the text this is: its last `most` units of UTF-16, or all of it when it is shorter, and
    /// without the half of a character that would begin with. Nothing if it is no text.
    fn end(&self, most: usize) -> Option<String> {
        let mut units = vec![0_u16; most];
        // SAFETY: only a text is asked for its length, and no more of it is copied than there is room.
        unsafe {
            if CFGetTypeID(self.0) != CFStringGetTypeID() {
                return None;
            }
            let length = usize::try_from(CFStringGetLength(self.0)).ok()?;
            let taken = length.min(most);
            units.truncate(taken);
            let stretch =
                Stretch { location: isize::try_from(length - taken).ok()?, length: isize::try_from(taken).ok()? };
            CFStringGetCharacters(self.0, stretch, units.as_mut_ptr());
        }
        let whole = match units.split_first() {
            Some((0xDC00..=0xDFFF, rest)) => rest,
            _ => units.as_slice(),
        };
        Some(String::from_utf16_lossy(whole))
    }

    /// The stretch of a text this is, if it is one.
    fn stretch(&self) -> Option<Stretch> {
        let mut stretch = Stretch::default();
        // SAFETY: only a value of Accessibility's is asked, for a kind that has the layout it is given.
        let is = unsafe {
            CFGetTypeID(self.0) == AXValueGetTypeID()
                && AXValueGetValue(self.0, STRETCH, (&raw mut stretch).cast()) != 0
        };
        is.then_some(stretch)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: made or copied for this, and not let go of before.
        unsafe { CFRelease(self.0) };
    }
}

/// Where the program `process` is kept.
fn kept(process: i32) -> String {
    let mut path = vec![0_u8; PATH];
    // SAFETY: the room is ours, with its true size.
    let length = unsafe { proc_pidpath(process, path.as_mut_ptr().cast(), PATH as u32) };
    path.truncate(usize::try_from(length).unwrap_or_default().min(PATH));
    String::from_utf8_lossy(&path).into_owned()
}

/// What stands before the cursor of the program in front, or before what is marked there. May take as
/// long as that program takes to answer: [`super::super::before`] is what does not wait for it.
pub fn stands() -> Before {
    // SAFETY: plain calls; the one element that stands for every program is ours to let go of.
    let system = unsafe {
        if AXIsProcessTrusted() == 0 {
            return Before::Unseen;
        }
        Owned::new(AXUIElementCreateSystemWide())
    };
    let Some(system) = system else { return Before::Unseen };
    // SAFETY: an element that lives. Set for the one that stands for every program, it holds for all.
    unsafe { AXUIElementSetMessagingTimeout(system.0, ANSWER) };
    let Some(focused) = system.says(c"AXFocusedUIElement") else { return Before::Unseen };
    let mut process = 0;
    // SAFETY: an element that lives, and a number of ours to write to.
    let told = unsafe {
        AXUIElementSetMessagingTimeout(focused.0, ANSWER);
        AXUIElementGetPid(focused.0, &raw mut process) == 0
    };
    if !told || u32::try_from(process).is_ok_and(|process| process == std::process::id()) {
        return Before::Unseen;
    }
    let kept = kept(process);
    if TERMINALS.iter().any(|terminal| kept.contains(*terminal)) {
        return Before::Prompt;
    }
    let blind =
        |name: &CStr| focused.says(name).and_then(|kind| kind.end(64)).is_some_and(|kind| kind == "AXSecureTextField");
    if blind(c"AXRole") || blind(c"AXSubrole") {
        return Before::Blind;
    }
    let stands = || -> Option<String> {
        let marked = focused.says(c"AXSelectedTextRange")?.stretch()?;
        // The few units of UTF-16 before it, or as many as there are.
        let units = marked.location.min(isize::try_from(FEW).ok()?);
        let asked = Stretch { location: marked.location - units, length: units };
        // SAFETY: the stretch is copied into a value that is ours.
        let asked = Owned::new(unsafe { AXValueCreate(STRETCH, (&raw const asked).cast()) }).filter(|_| units > 0)?;
        let (name, mut text) = (Owned::text(c"AXStringForRange")?, null());
        // SAFETY: an element, a text and a value that live for the call; what is copied out is ours.
        let status = unsafe { AXUIElementCopyParameterizedAttributeValue(focused.0, name.0, asked.0, &raw mut text) };
        // A program may hand over more than it was asked for: only its end is looked at.
        Owned::new(text).filter(|_| status == 0)?.end(FEW)
    };
    stands().filter(|few| !few.is_empty()).map_or(Before::Unseen, Before::Stands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_system_is_handed_has_its_size() {
        assert_eq!(size_of::<Stretch>(), 2 * size_of::<usize>());
    }

    #[test]
    fn only_the_end_of_a_text_is_taken() {
        let text = Owned::text(c"Hello there").expect("a text");
        assert_eq!(text.end(2).as_deref(), Some("re"));
        assert_eq!(text.end(64).as_deref(), Some("Hello there"));
        assert_eq!(Owned::text(c"").expect("a text").end(2).as_deref(), Some(""));
        // More than one unit of UTF-16 is still one character.
        let face = Owned::text(c"a\u{1F600}").expect("a text");
        assert_eq!(
            (face.end(2).as_deref(), face.end(1).as_deref(), face.end(3).as_deref()),
            (Some("😀"), Some(""), Some("a😀"))
        );
        assert!(text.stretch().is_none(), "a text is no stretch of one");
    }

    #[test]
    fn a_stretch_goes_into_a_value_and_comes_back() {
        let stretch = Stretch { location: 7, length: 2 };
        // SAFETY: the stretch is copied into a value that is ours.
        let value = Owned::new(unsafe { AXValueCreate(STRETCH, (&raw const stretch).cast()) }).expect("a value");
        let back = value.stretch().expect("a stretch");
        assert_eq!((back.location, back.length), (7, 2));
        assert!(value.end(2).is_none(), "a stretch is no text");
    }

    #[test]
    fn a_program_is_known_by_where_it_is_kept() {
        let own = kept(i32::try_from(std::process::id()).expect("a number that fits"));
        assert!(own.contains("atroxabot"), "{own}");
        assert!(!TERMINALS.iter().any(|terminal| own.contains(*terminal)));
        assert_eq!(kept(i32::MAX), "", "a program that is not there");
    }

    #[test]
    fn asking_never_takes_long_and_never_asks_this_program() {
        let start = std::time::Instant::now();
        // Whatever is in front as this runs, and whether or not the tests may ask: an answer in time.
        let _ = super::super::super::before();
        assert!(start.elapsed() < std::time::Duration::from_millis(900));
    }
}
