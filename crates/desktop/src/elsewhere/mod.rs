//! Dictating in other programs: the keys that work wherever the user is ([`chord`]), putting the words where
//! they type ([`paste`]), and the small picture over every window that shows they are heard.
//!
//! What a platform cannot do it says ([`Elsewhere::trouble`], [`Pasted::Copied`]) rather than doing nothing.
//! Nothing here runs before the user chose keys, and nothing of what they press is kept, told or looked at
//! beyond whether it is those keys. Of what a program presses, only this is told, once for a dictation:
//! that it pasted or typed while the user dictated ([`Pressed::Written`]), since then it listens to the
//! same keys and both write what was said. Windows says which keys a program pressed; the others do not.

mod chord;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

pub use chord::{Chord, Pressed};
#[cfg(target_os = "linux")]
pub use platform::ask;
pub use platform::{paste, screen};

use crate::log;

/// What became of a text that was to go where the user types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pasted {
    /// It is there.
    There,
    /// It is on the clipboard, and what the user is to know of that: nothing when they asked for it.
    Copied(String),
}

/// A picture to show over every window: its pixels with their colours multiplied by their alpha, as blue,
/// green, red, alpha, row by row from the top.
#[derive(Debug, Clone)]
pub struct Picture {
    /// Its size in pixels.
    pub size: (u32, u32),
    /// Its pixels.
    pub pixels: Vec<u8>,
    /// Where its left top corner goes, in pixels of the desktop.
    pub at: (i32, i32),
}

/// A screen: the part of it that no taskbar or menu bar covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// Its left top corner, in pixels of the desktop.
    pub at: (i32, i32),
    /// Its size in pixels.
    pub size: (i32, i32),
    /// Pixels for each logical pixel.
    pub scale: f32,
}

/// The keys that work in every program, and the picture over all of them. Dropping it ends both.
pub struct Elsewhere {
    desk: Result<platform::Desk, String>,
}

impl Elsewhere {
    /// Ready for keys to watch. `tell` hears what the user presses, from a thread that may not be held up.
    pub fn new(tell: impl Fn(Pressed) + Send + 'static) -> Self {
        let desk = platform::Desk::new(tell);
        if let Err(e) = &desk {
            log::error(format!("dictating in other programs does not work: {e}"));
        }
        Self { desk }
    }

    /// Watches for the keys written as `dictate` and `again`; what is empty is none.
    pub fn watch(&self, dictate: &str, again: &str) {
        if let Ok(desk) = &self.desk {
            desk.keys(Chord::parse(dictate), Chord::parse(again));
        }
    }

    /// Takes Esc from the other programs, while the user dictates.
    pub fn take_escape(&self, on: bool) {
        if let Ok(desk) = &self.desk {
            desk.take_escape(on);
        }
    }

    /// The user dictates, or no more: where the platform says which keys a program pressed, one that writes
    /// meanwhile is told of ([`Pressed::Written`]).
    pub fn dictating(&self, on: bool) {
        #[cfg(windows)]
        if let Ok(desk) = &self.desk {
            desk.dictating(on);
        }
        #[cfg(not(windows))]
        let _ = (&self.desk, on);
    }

    /// Takes every key, for the user to choose some, where the platform can; elsewhere the app's own window
    /// has to hear them ([`Chord::pressed`]).
    pub fn choose(&self, on: bool) {
        if let Ok(desk) = &self.desk {
            desk.choose(on);
        }
    }

    /// Shows `picture`, or takes it away.
    pub fn show(&self, picture: Option<Picture>) {
        if let Ok(desk) = &self.desk {
            desk.show(picture);
        }
    }

    /// Why it does not work here, if it does not.
    pub fn trouble(&self) -> Option<String> {
        match &self.desk {
            Ok(desk) => desk.trouble(),
            Err(why) => Some(why.clone()),
        }
    }
}
