//! Keys pressed together: how they are written down and read back, which of them may be taken from every
//! other program, and when they are down ([`Watcher`]).

use winit::keyboard::{KeyCode, ModifiersState};

/// What the key with the platform's logo is called here.
pub const META: &str = if cfg!(windows) {
    "Win"
} else if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Super"
};
/// What Alt is called here.
const ALT: &str = if cfg!(target_os = "macos") { "Option" } else { "Alt" };

/// The keys that can go with a modifier, or stand alone, and what each is called. Written down by these
/// names: renaming one loses the user's keys.
const KEYS: [(KeyCode, &str); 98] = [
    (KeyCode::Space, "Space"),
    (KeyCode::Enter, "Enter"),
    (KeyCode::Tab, "Tab"),
    (KeyCode::Backspace, "Backspace"),
    (KeyCode::Delete, "Delete"),
    (KeyCode::Insert, "Insert"),
    (KeyCode::Home, "Home"),
    (KeyCode::End, "End"),
    (KeyCode::PageUp, "Page Up"),
    (KeyCode::PageDown, "Page Down"),
    (KeyCode::ArrowUp, "Up"),
    (KeyCode::ArrowDown, "Down"),
    (KeyCode::ArrowLeft, "Left"),
    (KeyCode::ArrowRight, "Right"),
    (KeyCode::CapsLock, "Caps Lock"),
    (KeyCode::ScrollLock, "Scroll Lock"),
    (KeyCode::Pause, "Pause"),
    (KeyCode::ContextMenu, "Menu"),
    (KeyCode::Backquote, "`"),
    (KeyCode::Minus, "-"),
    (KeyCode::Equal, "="),
    (KeyCode::BracketLeft, "["),
    (KeyCode::BracketRight, "]"),
    (KeyCode::Backslash, "\\"),
    (KeyCode::IntlBackslash, "<"),
    (KeyCode::Semicolon, ";"),
    (KeyCode::Quote, "'"),
    (KeyCode::Comma, ","),
    (KeyCode::Period, "."),
    (KeyCode::Slash, "/"),
    (KeyCode::Digit0, "0"),
    (KeyCode::Digit1, "1"),
    (KeyCode::Digit2, "2"),
    (KeyCode::Digit3, "3"),
    (KeyCode::Digit4, "4"),
    (KeyCode::Digit5, "5"),
    (KeyCode::Digit6, "6"),
    (KeyCode::Digit7, "7"),
    (KeyCode::Digit8, "8"),
    (KeyCode::Digit9, "9"),
    (KeyCode::KeyA, "A"),
    (KeyCode::KeyB, "B"),
    (KeyCode::KeyC, "C"),
    (KeyCode::KeyD, "D"),
    (KeyCode::KeyE, "E"),
    (KeyCode::KeyF, "F"),
    (KeyCode::KeyG, "G"),
    (KeyCode::KeyH, "H"),
    (KeyCode::KeyI, "I"),
    (KeyCode::KeyJ, "J"),
    (KeyCode::KeyK, "K"),
    (KeyCode::KeyL, "L"),
    (KeyCode::KeyM, "M"),
    (KeyCode::KeyN, "N"),
    (KeyCode::KeyO, "O"),
    (KeyCode::KeyP, "P"),
    (KeyCode::KeyQ, "Q"),
    (KeyCode::KeyR, "R"),
    (KeyCode::KeyS, "S"),
    (KeyCode::KeyT, "T"),
    (KeyCode::KeyU, "U"),
    (KeyCode::KeyV, "V"),
    (KeyCode::KeyW, "W"),
    (KeyCode::KeyX, "X"),
    (KeyCode::KeyY, "Y"),
    (KeyCode::KeyZ, "Z"),
    (KeyCode::F1, "F1"),
    (KeyCode::F2, "F2"),
    (KeyCode::F3, "F3"),
    (KeyCode::F4, "F4"),
    (KeyCode::F5, "F5"),
    (KeyCode::F6, "F6"),
    (KeyCode::F7, "F7"),
    (KeyCode::F8, "F8"),
    (KeyCode::F9, "F9"),
    (KeyCode::F10, "F10"),
    (KeyCode::F11, "F11"),
    (KeyCode::F12, "F12"),
    (KeyCode::F13, "F13"),
    (KeyCode::F14, "F14"),
    (KeyCode::F15, "F15"),
    (KeyCode::F16, "F16"),
    (KeyCode::F17, "F17"),
    (KeyCode::F18, "F18"),
    (KeyCode::F19, "F19"),
    (KeyCode::F20, "F20"),
    (KeyCode::F21, "F21"),
    (KeyCode::F22, "F22"),
    (KeyCode::F23, "F23"),
    (KeyCode::F24, "F24"),
    (KeyCode::Numpad0, "Num 0"),
    (KeyCode::NumpadDecimal, "Num ."),
    (KeyCode::NumpadEnter, "Num Enter"),
    (KeyCode::NumpadAdd, "Num Plus"),
    (KeyCode::ControlRight, "Right Ctrl"),
    (KeyCode::AltRight, "Right Alt"),
    (KeyCode::ShiftRight, "Right Shift"),
    (KeyCode::SuperRight, "Right Win"),
];

/// Which modifiers are down, on either side of the keyboard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    /// Ctrl.
    pub ctrl: bool,
    /// Alt; Option on macOS.
    pub alt: bool,
    /// Shift.
    pub shift: bool,
    /// The key with the platform's logo.
    pub meta: bool,
}

impl Mods {
    /// How many are down.
    fn count(self) -> usize {
        [self.ctrl, self.alt, self.shift, self.meta].into_iter().filter(|down| *down).count()
    }

    /// Whether every one of `wanted` is down.
    fn hold(self, wanted: Self) -> bool {
        (self.ctrl || !wanted.ctrl)
            && (self.alt || !wanted.alt)
            && (self.shift || !wanted.shift)
            && (self.meta || !wanted.meta)
    }

    /// The same with the modifier `key` is down or up, if it is one.
    #[must_use]
    pub fn with(mut self, key: KeyCode, down: bool) -> Self {
        match key {
            KeyCode::ControlLeft | KeyCode::ControlRight => self.ctrl = down,
            KeyCode::AltLeft | KeyCode::AltRight => self.alt = down,
            KeyCode::ShiftLeft | KeyCode::ShiftRight => self.shift = down,
            KeyCode::SuperLeft | KeyCode::SuperRight => self.meta = down,
            _ => {}
        }
        self
    }
}

/// Whether `key` is a modifier.
fn is_modifier(key: KeyCode) -> bool {
    Mods::default().with(key, true).count() > 0
}

/// Keys pressed together: modifiers with a key, two modifiers or more, or one key that nobody types with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Chord {
    /// The modifiers.
    pub mods: Mods,
    /// The key that goes with them. A modifier at the right of the keyboard can stand here, alone.
    pub key: Option<KeyCode>,
}

impl Chord {
    /// The chord written as `text`, if it is one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut chord = Self::default();
        for part in text.split('+').map(str::trim) {
            match part {
                "Ctrl" => chord.mods.ctrl = true,
                "Alt" | "Option" => chord.mods.alt = true,
                "Shift" => chord.mods.shift = true,
                "Win" | "Cmd" | "Super" => chord.mods.meta = true,
                _ if chord.key.is_some() => return None,
                _ => chord.key = Some(KEYS.iter().find(|(_, name)| *name == part)?.0),
            }
        }
        chord.problem().is_none().then_some(chord)
    }

    /// What its keys are called, one by one.
    #[must_use]
    pub fn names(self) -> Vec<&'static str> {
        let mods = self.mods;
        let held = [(mods.ctrl, "Ctrl"), (mods.alt, ALT), (mods.shift, "Shift"), (mods.meta, META)];
        let key = self.key.and_then(|key| KEYS.iter().find(|(code, _)| *code == key)).map(|(_, name)| *name);
        held.into_iter().filter(|(down, _)| *down).map(|(_, name)| name).chain(key).collect()
    }

    /// How it is written down.
    #[must_use]
    pub fn text(self) -> String {
        self.names().join("+")
    }

    /// The chord of a key pressed in the app's own window.
    #[must_use]
    pub fn pressed(key: KeyCode, mods: ModifiersState) -> Option<Self> {
        let mods =
            Mods { ctrl: mods.control_key(), alt: mods.alt_key(), shift: mods.shift_key(), meta: mods.super_key() };
        (!is_modifier(key) && KEYS.iter().any(|(code, _)| *code == key)).then_some(Self { mods, key: Some(key) })
    }

    /// Whether letting go of `key` is letting go of the chord: its key, or one of its modifiers.
    #[must_use]
    pub fn lets_go(self, key: KeyCode) -> bool {
        let one = Mods::default().with(key, true);
        let mods = self.mods;
        self.key == Some(key)
            || (one.ctrl && mods.ctrl)
            || (one.alt && mods.alt)
            || (one.shift && mods.shift)
            || (one.meta && mods.meta)
    }

    /// Why it cannot be taken from every other program, if it cannot.
    #[must_use]
    pub fn problem(self) -> Option<&'static str> {
        let Some(key) = self.key else {
            if !cfg!(windows) {
                return Some("Add a key that is not Ctrl, Alt, Shift or the like.");
            }
            return (self.mods.count() < 2).then_some("Add another key: this one is used for too much else.");
        };
        if KEYS.iter().all(|(code, _)| *code != key) {
            return Some("This key cannot be used.");
        }
        if is_modifier(key) {
            return match () {
                () if !cfg!(windows) => Some("Add a key that is not Ctrl, Alt, Shift or the like."),
                () if self.mods.count() > 0 => Some("This key only works alone."),
                () => None,
            };
        }
        let alone = matches!(
            key,
            KeyCode::Pause | KeyCode::ScrollLock | KeyCode::Insert | KeyCode::ContextMenu | KeyCode::CapsLock
        ) || (KeyCode::F1..=KeyCode::F24).contains(&key);
        let mods = self.mods;
        if !alone && !mods.ctrl && !mods.alt && !mods.meta {
            return Some(if cfg!(target_os = "macos") {
                "Add Ctrl, Option or Cmd: this key is needed to type."
            } else {
                "Add Ctrl, Alt or Win: this key is needed to type."
            });
        }
        // Whoever takes one of these from every program takes it from the user.
        let only_ctrl = mods.ctrl && !mods.alt && !mods.shift && !mods.meta;
        let only_meta = mods.meta && !mods.alt && !mods.shift && !mods.ctrl;
        let editing = matches!(key, KeyCode::KeyC | KeyCode::KeyV | KeyCode::KeyX | KeyCode::KeyZ | KeyCode::KeyA);
        let main = if cfg!(target_os = "macos") { only_meta } else { only_ctrl };
        if main && editing {
            return Some("Every program needs these keys to copy and paste.");
        }
        if cfg!(windows) && mods.ctrl && mods.alt && key == KeyCode::Delete || (only_meta && key == KeyCode::KeyL) {
            return Some("The system keeps these keys for itself.");
        }
        None
    }
}

/// What the user did with the keys they chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    /// The keys that dictate went down.
    Down,
    /// And up again.
    Up,
    /// Another key came with them: they were meant for something else.
    Aborted,
    /// The user switches windows while they are down: what they began goes on without them.
    Stays,
    /// The keys that paste the last dictation again.
    Again,
    /// Esc, while they dictate.
    Escape,
    /// Told by a command rather than by keys, where nobody may watch them: a dictation begins and goes on by
    /// itself, or the one that goes on is written down.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "only Linux has the command"))]
    Toggle,
    /// By a command: a dictation begins, and goes on by itself.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "only Linux has the command"))]
    Begin,
    /// By a command: the one that goes on is written down.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "only Linux has the command"))]
    End,
    /// While keys are being chosen: these are down so far.
    Choosing(Chord),
    /// While keys are being chosen: these were pressed; none for Esc.
    Chosen(Option<Chord>),
    /// Nothing the user pressed: while they dictated, another program wrote where they type. It very
    /// likely listens to the same keys, and both write what was said.
    #[cfg_attr(not(windows), allow(dead_code, reason = "only Windows says which keys a program pressed"))]
    Written,
}

/// What to do with a key that went up or down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code, reason = "elsewhere the system watches the keys itself"))]
pub struct Verdict {
    /// What to tell the app.
    pub said: Option<Pressed>,
    /// Keep the key from every other program.
    pub taken: bool,
    /// Alt or the Windows key is down for these keys: were nothing else pressed, letting go of it would open
    /// a menu.
    pub masks: bool,
}

/// How long after a key last told it is still down it counts as let go of, unseen, in milliseconds: a held
/// key repeats more often than this.
pub const FORGOTTEN: u32 = 1_300;
/// How long after a dictation another program's writing still goes with it, in milliseconds: one that
/// listened to the same keys is done about as soon as this app is.
const AFTER: u32 = 2_000;
/// How long after modifiers alone went down another key still makes them the start of other keys, in
/// milliseconds. Whoever held them for longer speaks, and pastes something meanwhile.
const MEANT: u32 = 700;

/// Follows which keys are down and says when they are the user's.
#[derive(Debug, Clone, Default)]
#[cfg_attr(not(windows), allow(dead_code, reason = "elsewhere the system watches the keys itself"))]
pub struct Watcher {
    /// The keys that dictate.
    pub dictate: Option<Chord>,
    /// The keys that paste the last dictation again.
    pub again: Option<Chord>,
    /// Esc is taken: the user dictates.
    pub escape: bool,
    /// The keys that dictate are down.
    active: bool,
    /// When they went down.
    since: u32,
    /// Keys that were kept from the other programs, and when each last told it is down: so are their
    /// repeats and their way up.
    taken: Vec<(KeyCode, u32)>,
    /// The user chooses keys: what is down of them.
    choosing: Option<Chosen>,
    /// The user dictates, with keys or without: from when they begin until their words are there.
    dictating: bool,
    /// When their words were last there.
    ended: Option<u32>,
    /// Another program wrote during this dictation, which was told.
    wrote: bool,
}

/// The keys being chosen.
#[derive(Debug, Clone, Copy, Default)]
struct Chosen {
    /// The modifiers down now.
    now: Mods,
    /// All that were down since the first.
    most: Mods,
    /// The modifier at the right that was the only key pressed.
    right: Option<KeyCode>,
}

#[cfg_attr(not(windows), allow(dead_code, reason = "elsewhere the system watches the keys itself"))]
impl Watcher {
    /// Starts or stops letting the user choose keys.
    pub fn choose(&mut self, on: bool) {
        self.choosing = on.then(Chosen::default);
        self.active = false;
    }

    /// The user begins to dictate, or their words are there (or forgotten), at `now` (in milliseconds).
    pub fn dictate(&mut self, on: bool, now: u32) {
        if on {
            (self.wrote, self.ended) = (false, None);
        } else if self.dictating {
            self.ended = Some(now);
        }
        self.dictating = on;
    }

    /// A program pressed `key` at `now` with `mods` down, or typed a character, which has no key. Says,
    /// once for a dictation, that it wrote where the user types while they dictated or right after: keys
    /// that paste (Ctrl+V, Shift+Insert, with Shift for a terminal) or a character. Of anything else a
    /// program presses, and of all of it while nobody dictates, nothing is said.
    pub fn written(&mut self, key: Option<KeyCode>, mods: Mods, now: u32) -> Option<Pressed> {
        let writes = match key {
            None => true,
            Some(KeyCode::KeyV) => mods.ctrl && !mods.alt && !mods.meta,
            Some(KeyCode::Insert) => mods.shift && !mods.ctrl && !mods.alt && !mods.meta,
            Some(_) => false,
        };
        let meanwhile = self.dictating || self.ended.is_some_and(|ended| now.wrapping_sub(ended) < AFTER);
        (writes && meanwhile && !std::mem::replace(&mut self.wrote, true)).then_some(Pressed::Written)
    }

    /// Whether keys are down that were taken, or are the user's.
    pub fn is_busy(&self) -> bool {
        self.active || !self.taken.is_empty() || self.choosing.is_some()
    }

    /// `key` went `down` or up at `now` (in milliseconds), after which `mods` are down.
    pub fn key(&mut self, key: KeyCode, down: bool, mods: Mods, now: u32) -> Verdict {
        let known = self.taken.iter().position(|(taken, _)| *taken == key);
        if self.choosing.is_some() {
            let said = self.chosen(key, down);
            match (known, down) {
                (Some(at), false) => drop(self.taken.remove(at)),
                (None, true) => self.taken.push((key, now)),
                // Down from before: its way up is the other programs'.
                (None, false) => return Verdict { said, ..Verdict::default() },
                (Some(_), true) => {}
            }
            return Verdict { said, taken: true, masks: false };
        }
        // What was taken stays taken until it is up.
        if let Some(at) = known {
            if !down {
                self.taken.remove(at);
                let up = self.active && self.dictate.is_some_and(|chord| chord.key == Some(key));
                return Verdict { said: up.then(|| self.ended(Pressed::Up)), taken: true, masks: false };
            }
            if now.wrapping_sub(self.taken[at].1) < FORGOTTEN {
                self.taken[at].1 = now;
                return Verdict { taken: true, ..Verdict::default() };
            }
            // Its way up went unseen, as when the screen was locked meanwhile: this is a new press.
            self.taken.remove(at);
            self.active = false;
        }
        if self.active {
            return self.held(key, down, mods, now);
        }
        if !down {
            return Verdict::default();
        }
        if self.escape && key == KeyCode::Escape && mods == Mods::default() {
            self.taken.push((key, now));
            return Verdict { said: Some(Pressed::Escape), taken: true, masks: false };
        }
        for (chord, pressed) in [(self.dictate, Pressed::Down), (self.again, Pressed::Again)] {
            let Some(chord) = chord else { continue };
            let alone = chord.key.is_some_and(is_modifier);
            // A modifier that stands alone is itself one of those down.
            let wanted = if alone { chord.mods.with(key, true) } else { chord.mods };
            let starts = match chord.key {
                Some(wanted) => wanted == key,
                None => is_modifier(key),
            };
            if !starts || mods != wanted {
                continue;
            }
            (self.active, self.since) = (pressed == Pressed::Down, now);
            // Modifiers are left to the other programs, which would otherwise think one is still down.
            let taken = !is_modifier(key);
            if taken {
                self.taken.push((key, now));
            }
            return Verdict { said: Some(pressed), taken, masks: wanted.alt || wanted.meta };
        }
        Verdict::default()
    }

    /// A key while those that dictate are down, which is none of them that was taken.
    fn held(&mut self, key: KeyCode, down: bool, mods: Mods, now: u32) -> Verdict {
        let Some(chord) = self.dictate else {
            return Verdict { said: Some(self.ended(Pressed::Up)), ..Verdict::default() };
        };
        let alone = chord.key.filter(|key| is_modifier(*key));
        let wanted = alone.map_or(chord.mods, |key| chord.mods.with(key, true));
        let new = now.wrapping_sub(self.since) < MEANT;
        let said = if down && key == KeyCode::Tab && (mods.alt || mods.meta) && !new {
            Some(self.ended(Pressed::Stays))
        } else if down && !is_modifier(key) && chord.key.is_none_or(is_modifier) && new {
            // Ctrl+Alt was the start of Ctrl+Alt+T.
            Some(self.ended(Pressed::Aborted))
        } else if mods.hold(wanted) {
            None
        } else {
            Some(self.ended(Pressed::Up))
        };
        Verdict { said, ..Verdict::default() }
    }

    fn ended(&mut self, how: Pressed) -> Pressed {
        self.active = false;
        how
    }

    /// A key while the user chooses theirs.
    fn chosen(&mut self, key: KeyCode, down: bool) -> Option<Pressed> {
        let chosen = self.choosing.as_mut()?;
        if key == KeyCode::Escape && chosen.now == Mods::default() {
            return down.then(|| self.settled(None));
        }
        if !is_modifier(key) {
            let chord = Chord { mods: chosen.now, key: Some(key) };
            return down.then(|| self.settled(Some(chord)));
        }
        if down {
            let first = chosen.most == Mods::default();
            chosen.now = chosen.now.with(key, true);
            if chosen.now != chosen.most {
                let right = matches!(
                    key,
                    KeyCode::ControlRight | KeyCode::AltRight | KeyCode::ShiftRight | KeyCode::SuperRight
                );
                chosen.right = (first && right).then_some(key);
                chosen.most = chosen.now;
            }
            return Some(Pressed::Choosing(Chord { mods: chosen.now, key: None }));
        }
        chosen.now = chosen.now.with(key, false);
        let Chosen { now, most, right } = *chosen;
        if now != Mods::default() {
            return None;
        }
        // All are up again, and no other key came: two of them will do, or one at the right.
        let chord = match right {
            Some(key) => Chord { mods: Mods::default(), key: Some(key) },
            None => Chord { mods: most, key: None },
        };
        if most.count() < 2 && right.is_none() {
            self.choosing = Some(Chosen::default());
            return Some(Pressed::Choosing(Chord::default()));
        }
        Some(self.settled(Some(chord)))
    }

    fn settled(&mut self, chord: Option<Chord>) -> Pressed {
        self.choosing = None;
        Pressed::Chosen(chord)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false, meta: false };
    const NONE: Mods = Mods { ctrl: false, alt: false, shift: false, meta: false };

    /// Presses `keys` one after the other, 50 ms apart, as a keyboard whose modifiers are where they are
    /// pressed to be; returns what was said, and what was kept from the other programs.
    fn press(watcher: &mut Watcher, keys: &[(KeyCode, bool)]) -> (Vec<Pressed>, Vec<bool>) {
        let (mut mods, mut now) = (Mods::default(), 1_000);
        let mut said = Vec::new();
        let taken = keys
            .iter()
            .map(|(key, down)| {
                mods = mods.with(*key, *down);
                now += 50;
                let verdict = watcher.key(*key, *down, mods, now);
                said.extend(verdict.said);
                verdict.taken
            })
            .collect();
        (said, taken)
    }

    #[test]
    fn a_chord_is_written_down_and_read_back() {
        for text in ["Ctrl+Space", "Ctrl+Shift+D", "F13", "Ctrl+Page Up", "Ctrl+-", "Pause"] {
            assert_eq!(Chord::parse(text).map(Chord::text).as_deref(), Some(text));
        }
        assert_eq!(Chord::parse("Cmd+Space").map(|chord| chord.mods.meta), Some(true), "from another computer");
        // What pastes is Cmd+V on a Mac, and Ctrl+V everywhere else: nobody takes that from every program.
        let pastes = if cfg!(target_os = "macos") { "Cmd+V" } else { "Ctrl+V" };
        for text in ["", "Ctrl", "A", "Shift+A", "Ctrl+A+B", "Ctrl+Nothing", "+", pastes] {
            assert_eq!(Chord::parse(text), None, "{text}");
        }
        assert_eq!(Chord::parse("Ctrl+Alt").is_some(), cfg!(windows));
        assert_eq!(Chord::parse("Right Ctrl").is_some(), cfg!(windows));
    }

    #[test]
    fn a_chord_is_let_go_of_with_any_of_its_keys() {
        let chord = Chord::parse("Ctrl+Space").expect("a chord");
        for key in [KeyCode::Space, KeyCode::ControlLeft, KeyCode::ControlRight] {
            assert!(chord.lets_go(key), "{key:?}");
        }
        for key in [KeyCode::ShiftLeft, KeyCode::AltLeft, KeyCode::KeyA, KeyCode::Escape] {
            assert!(!chord.lets_go(key), "{key:?} is none of them");
        }
    }

    #[test]
    fn every_key_has_a_name_of_its_own() {
        for (index, (code, name)) in KEYS.iter().enumerate() {
            assert!(!name.contains('+'), "{name} could not be read back");
            assert!(KEYS[index + 1..].iter().all(|(other, named)| other != code && named != name), "{name} twice");
        }
    }

    #[test]
    fn a_key_with_a_modifier_is_held_and_let_go_of() {
        let mut watcher = Watcher { dictate: Chord::parse("Ctrl+Space"), ..Watcher::default() };
        let keys = [
            (KeyCode::ControlLeft, true),
            (KeyCode::Space, true),
            (KeyCode::Space, true),
            (KeyCode::Space, true),
            (KeyCode::Space, false),
            (KeyCode::ControlLeft, false),
        ];
        let (said, taken) = press(&mut watcher, &keys);
        assert_eq!(said, [Pressed::Down, Pressed::Up], "its repeats say nothing");
        assert_eq!(taken, [false, true, true, true, true, false], "other programs see no space");
        assert!(!watcher.is_busy());
        // The modifier first: up at once, and the space that is still down reaches nobody.
        let keys = [
            (KeyCode::ControlLeft, true),
            (KeyCode::Space, true),
            (KeyCode::ControlLeft, false),
            (KeyCode::Space, true),
            (KeyCode::Space, false),
        ];
        let (said, taken) = press(&mut watcher, &keys);
        assert_eq!(said, [Pressed::Down, Pressed::Up]);
        assert_eq!(taken, [false, true, false, true, true]);
        // With another modifier it is somebody else's.
        let keys = [(KeyCode::ControlLeft, true), (KeyCode::ShiftLeft, true), (KeyCode::Space, true)];
        assert_eq!(press(&mut watcher, &keys), (vec![], vec![false, false, false]));
        assert_eq!(watcher.key(KeyCode::Space, true, NONE, 9_000), Verdict::default(), "a space is a space");
    }

    #[test]
    fn modifiers_alone_give_way_to_a_key_that_comes_with_them() {
        let both = Chord { mods: Mods { alt: true, ..CTRL }, key: None };
        let mut watcher = Watcher { dictate: Some(both), ..Watcher::default() };
        let keys = [
            (KeyCode::ControlLeft, true),
            (KeyCode::AltLeft, true),
            (KeyCode::AltLeft, false),
            (KeyCode::ControlLeft, false),
        ];
        assert_eq!(press(&mut watcher, &keys), (vec![Pressed::Down, Pressed::Up], vec![false; 4]));
        let keys = [(KeyCode::ControlLeft, true), (KeyCode::AltLeft, true), (KeyCode::KeyT, true)];
        assert_eq!(press(&mut watcher, &keys), (vec![Pressed::Down, Pressed::Aborted], vec![false; 3]));
        let right = Chord { mods: NONE, key: Some(KeyCode::ControlRight) };
        let mut watcher = Watcher { dictate: Some(right), ..Watcher::default() };
        let keys = [(KeyCode::ControlRight, true), (KeyCode::ControlRight, true), (KeyCode::ControlRight, false)];
        assert_eq!(press(&mut watcher, &keys).0, [Pressed::Down, Pressed::Up]);
        assert_eq!(press(&mut watcher, &[(KeyCode::ControlLeft, true)]).0, [], "the one at the left is not it");
    }

    #[test]
    fn what_is_pressed_while_they_speak_does_not_end_it() {
        // Ctrl+V with Ctrl+Space down, and with modifiers alone once they were held for a while.
        for chord in ["Ctrl+Space", "Right Ctrl"].into_iter().filter_map(Chord::parse) {
            let mut watcher = Watcher { dictate: Some(chord), ..Watcher::default() };
            assert_eq!(watcher.key(chord.key.expect("a key"), true, CTRL, 1_000).said, Some(Pressed::Down));
            assert_eq!(watcher.key(KeyCode::KeyV, true, CTRL, 1_000 + MEANT), Verdict::default(), "{chord:?}");
            assert_eq!(watcher.key(KeyCode::KeyV, false, CTRL, 1_100 + MEANT), Verdict::default());
            assert_eq!(watcher.key(KeyCode::ControlRight, false, NONE, 5_000).said, Some(Pressed::Up));
        }
        // Another window: it goes on, and letting go of the keys says nothing any more.
        let mut watcher = Watcher { dictate: Chord::parse("Ctrl+Space"), ..Watcher::default() };
        let switches = Mods { alt: true, ..CTRL };
        watcher.key(KeyCode::Space, true, CTRL, 1_000);
        let verdict = watcher.key(KeyCode::Tab, true, switches, 2_500);
        assert_eq!((verdict.said, verdict.taken), (Some(Pressed::Stays), false), "the system still gets it");
        assert_eq!(watcher.key(KeyCode::Space, false, switches, 2_600), Verdict { taken: true, ..Verdict::default() });
        assert_eq!(watcher.key(KeyCode::ControlLeft, false, NONE, 2_700), Verdict::default());
        assert_eq!(watcher.key(KeyCode::Space, true, CTRL, 9_000).said, Some(Pressed::Down), "and again ends it");
    }

    #[test]
    fn a_menu_key_is_told_to_open_no_menu() {
        let mut watcher = Watcher { dictate: Chord::parse("Alt+Space"), ..Watcher::default() };
        let alt = Mods { alt: true, ..NONE };
        assert!(watcher.key(KeyCode::Space, true, alt, 0).masks);
        let mut watcher = Watcher { dictate: Chord::parse("Ctrl+Space"), ..Watcher::default() };
        assert!(!watcher.key(KeyCode::Space, true, CTRL, 0).masks);
    }

    #[test]
    fn a_key_whose_way_up_went_unseen_works_again() {
        let mut watcher = Watcher { dictate: Chord::parse("Ctrl+Space"), ..Watcher::default() };
        assert_eq!(watcher.key(KeyCode::Space, true, CTRL, 1_000).said, Some(Pressed::Down));
        assert_eq!(watcher.key(KeyCode::Space, true, CTRL, 1_500).said, None, "a repeat");
        assert_eq!(watcher.key(KeyCode::Space, true, CTRL, 60_000).said, Some(Pressed::Down));
    }

    #[test]
    fn esc_is_taken_only_while_they_dictate() {
        let mut watcher = Watcher { dictate: Chord::parse("Ctrl+Space"), ..Watcher::default() };
        assert_eq!(watcher.key(KeyCode::Escape, true, NONE, 0), Verdict::default());
        watcher.escape = true;
        assert_eq!(press(&mut watcher, &[(KeyCode::Escape, true)]), (vec![Pressed::Escape], vec![true]));
        watcher.escape = false;
        assert!(watcher.key(KeyCode::Escape, false, NONE, 1_100).taken, "its way up too, though they stopped");
    }

    #[test]
    fn a_program_that_writes_while_they_dictate_is_told_of_once() {
        const SHIFT: Mods = Mods { ctrl: false, alt: false, shift: true, meta: false };
        const CTRL_SHIFT: Mods = Mods { ctrl: true, alt: false, shift: true, meta: false };
        const CTRL_ALT: Mods = Mods { ctrl: true, alt: true, shift: false, meta: false };
        let mut watcher = Watcher { dictate: Chord::parse("Ctrl+Space"), ..Watcher::default() };
        // Nobody dictates: whatever a program pastes or types is nobody's business.
        assert_eq!(watcher.written(Some(KeyCode::KeyV), CTRL, 1_000), None);
        assert_eq!(watcher.written(None, NONE, 1_000), None);

        // They dictate, and a program pastes: said once, however much it writes.
        watcher.dictate(true, 2_000);
        assert_eq!(watcher.written(Some(KeyCode::KeyC), CTRL, 2_100), None, "a copy writes nothing");
        assert_eq!(watcher.written(Some(KeyCode::KeyV), NONE, 2_100), None, "a letter it pressed is no paste");
        assert_eq!(watcher.written(Some(KeyCode::KeyV), CTRL_ALT, 2_100), None, "nor is AltGr with a letter");
        assert_eq!(watcher.written(Some(KeyCode::Insert), NONE, 2_100), None);
        assert_eq!(watcher.written(Some(KeyCode::KeyV), CTRL, 2_200), Some(Pressed::Written));
        assert_eq!(watcher.written(Some(KeyCode::KeyV), CTRL, 2_300), None, "told already");
        assert_eq!(watcher.written(None, NONE, 2_400), None);

        // The next dictation is another: a terminal's paste, the old one, and typed characters count too.
        for (key, mods) in [(Some(KeyCode::KeyV), CTRL_SHIFT), (Some(KeyCode::Insert), SHIFT), (None, NONE)] {
            watcher.dictate(false, 3_000);
            watcher.dictate(true, 3_500);
            assert_eq!(watcher.written(key, mods, 3_600), Some(Pressed::Written), "{key:?}");
        }

        // Right after their words are there it still goes with them: the other was a little slower.
        watcher.dictate(false, 5_000);
        watcher.dictate(true, 6_000);
        watcher.dictate(false, 9_000);
        assert_eq!(watcher.written(Some(KeyCode::KeyV), CTRL, 9_000 + AFTER - 1), Some(Pressed::Written));
        watcher.dictate(true, 20_000);
        watcher.dictate(false, 21_000);
        watcher.dictate(false, 60_000);
        assert_eq!(watcher.written(Some(KeyCode::KeyV), CTRL, 21_000 + AFTER), None, "later it is its own");

        // None of it changes what the user's own keys do, or keeps a key from anybody.
        assert_eq!(press(&mut watcher, &[(KeyCode::ControlLeft, true), (KeyCode::Space, true)]).0, [Pressed::Down]);
    }

    #[test]
    fn keys_are_chosen_by_pressing_them() {
        let choose = |keys: &[(KeyCode, bool)]| {
            let mut watcher = Watcher { dictate: Chord::parse("Ctrl+Space"), ..Watcher::default() };
            watcher.choose(true);
            let (said, taken) = press(&mut watcher, keys);
            assert!(taken.iter().all(|taken| *taken), "no other program sees them");
            said.last().copied()
        };
        let chosen = |text| Some(Pressed::Chosen(Chord::parse(text)));
        assert_eq!(choose(&[(KeyCode::ControlLeft, true), (KeyCode::Space, true)]), chosen("Ctrl+Space"));
        assert_eq!(choose(&[(KeyCode::F9, true)]), chosen("F9"));
        assert_eq!(choose(&[(KeyCode::Escape, true)]), Some(Pressed::Chosen(None)));
        let one = choose(&[(KeyCode::ControlLeft, true), (KeyCode::ControlLeft, false)]);
        assert_eq!(one, Some(Pressed::Choosing(Chord::default())), "Ctrl alone is too little");
        let right = choose(&[(KeyCode::ControlRight, true), (KeyCode::ControlRight, false)]);
        assert_eq!(right, Some(Pressed::Chosen(Some(Chord { mods: NONE, key: Some(KeyCode::ControlRight) }))));
        let two = choose(&[
            (KeyCode::ControlLeft, true),
            (KeyCode::SuperLeft, true),
            (KeyCode::SuperLeft, false),
            (KeyCode::ControlLeft, false),
        ]);
        let both = Chord { mods: Mods { meta: true, ..CTRL }, key: None };
        assert_eq!(two, Some(Pressed::Chosen(Some(both))));
    }
}
