//! Speaking instead of typing: where the words go (the message box, any other text box of the app (`place.rs`),
//! or whatever program the user types in),
//! what the keys and the microphone button do, and what shows meanwhile. The settings' page is `voice.rs`;
//! what needs a thread or a device is the app's ([`crate::speech`]).
//!
//! The rules:
//!
//! * **The user sends, nobody else.** What was said lands in the message box. It goes off only when they press
//!   Enter or the arrow, also while it is still being written down.
//! * **Hold, or tap.** Keys (or the button) held down listen until they are let go of; tapped, until they are
//!   pressed again. Which it was is told by when the keys went down and up, never by when the app heard of it.
//! * **There is always a way out.** Esc forgets a dictation at any moment until its words are there, also
//!   while they are still being written or the model is still being loaded, and wherever it is pressed.
//! * **No press is lost.** Keys pressed while the last words are still being written begin the next
//!   dictation as soon as those are there.
//! * **In this app the keys always work.** With the app in front its own window hears them too
//!   ([`Shell::own_speech_key`]): where the system lets no program watch the keys of another, and where
//!   whoever watches them stopped hearing. A press both heard is one press.
//! * **Nothing said is lost.** Words that cannot be put where they should go are on the clipboard, and what
//!   was said last can be had again.
//! * **Words go where they were meant to.** Looking at another session ends the dictation, and its words go
//!   to the session it was begun in. So does leaving a text box that is spoken to.
//! * **This app is no other program.** Its own boxes are never pasted into: the words are put there.
//! * **Two that listen are said.** Another program that writes where the user types while they dictate
//!   listens to the same keys, and both write what was said: the app says so once ([`Shell::another_wrote`]),
//!   and takes nothing away, which is the user's to settle.
//! * **The first words do not wait for the graphics driver.** A program that never had the user's model
//!   ready loads it once as it starts ([`Shell::get_ready`]): only for a model they chose, and once.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use atroxabot_core::speech::{self, Pace, Paces, Quiet, SaidBefore, SpeechModel, tidy};
use atroxabot_voice::hear::Listen;
use atroxabot_voice::{Cue, DictationEvent};

use super::place::{Place, Typing, standing};
use super::settings::{Settings, Tab};
use super::{Modal, Shell};
use crate::app::Action;
use crate::elsewhere::{Chord, Pasted, Pressed};
use crate::heard::{self, Heard, draw_sound, sweep};
use crate::paint::{Painter, Rect, fade, mix};
use crate::pill::{Mode, Pill};
use crate::speech::{Fetched, Found, Speak, SpeechEvent};
use crate::theme;
use crate::tip::Tip;
use crate::ui::{Ui, icon, icon_button, id};
use winit::keyboard::{KeyCode, ModifiersState};

/// Keys held for less than this were tapped.
const TAP: Duration = Duration::from_millis(350);
/// Pressed again this soon after a tap, they were tapped twice: that too means to go on listening.
const TWICE: Duration = Duration::from_millis(400);
/// Told of this soon after one another by whoever watches the keys in every program and by the app's own
/// window, the keys went down once: both heard the same press.
const SAME: Duration = Duration::from_millis(150);
/// How long a bar of the sound lasts.
const BAR: Duration = Duration::from_millis(66);
/// How many of them are kept: more than the message box is wide.
const BARS: usize = 160;
/// How long the pill says what became of a dictation that did not simply land where the user types.
const TOLD: Duration = Duration::from_millis(3_800);
/// Words that take longer than this to be there: the pill says what forgets them.
const WAITS: Duration = Duration::from_secs(2);

/// How long the pill says, once the user left for another program, that it still listens and for whom,
/// before it shows the words.
const STAYS: Duration = Duration::from_millis(2_500);

/// Where what is said goes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum To {
    /// The message box, for this owner of what is written ([`super::composer::next_of`]).
    Box(String),
    /// Another text box of this app.
    Place(Place),
    /// Wherever the user types, in another program.
    Elsewhere,
    /// Nowhere in particular: this app is in front, with nothing to type in. The words are on the clipboard.
    Clipboard,
}

impl To {
    /// Whether it is shown in this window, rather than by the pill.
    fn is_here(&self) -> bool {
        matches!(self, Self::Box(_) | Self::Place(_))
    }
}

/// How far a dictation is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    /// The user speaks.
    Listening,
    /// They are done, and the last of it is being written down.
    Writing,
    /// It is being tidied; this is what was heard.
    Tidying(String),
}

/// How loud it was, bar by bar, the newest last.
#[derive(Debug, Clone)]
struct Levels {
    bars: VecDeque<f32>,
    /// The loudest since the last bar, and when that began.
    loudest: f32,
    since: Instant,
}

impl Levels {
    fn new() -> Self {
        Self { bars: VecDeque::with_capacity(BARS), loudest: 0.0, since: Instant::now() }
    }

    fn push(&mut self, level: f32) {
        self.loudest = self.loudest.max(level);
        let passed = self.since.elapsed();
        if passed < BAR {
            return;
        }
        // After a hitch the bars catch up, all as loud.
        for _ in 0..(passed.as_millis() / BAR.as_millis()).min(BARS as u128) {
            if self.bars.len() == BARS {
                self.bars.pop_front();
            }
            self.bars.push_back(self.loudest);
        }
        (self.loudest, self.since) = (level, Instant::now());
    }

    /// How far the next bar is on its way, `0..=1`.
    fn on_its_way(&self) -> f32 {
        (self.since.elapsed().as_secs_f32() / BAR.as_secs_f32()).min(1.0)
    }
}

/// Somebody is speaking, or was until just now.
struct Dictating {
    /// Which dictation it is: an answer about one before it is dropped.
    take: u64,
    to: To,
    phase: Phase,
    /// It goes on without keys being held.
    locked: bool,
    /// When the keys or the button went down, and when it was locked.
    pressed: Instant,
    locked_at: Instant,
    since: Instant,
    /// Since when the user is done, and their words are waited for.
    done: Option<Instant>,
    levels: Levels,
    /// Nothing at all comes from the microphone.
    silent: bool,
    /// What was heard so far: what will not change any more, and what still may.
    sure: String,
    guess: String,
    /// It is sent as soon as it is written: the user pressed Enter meanwhile.
    send: bool,
    /// The mouse began it, on the microphone, and has not let go since.
    by_mouse: bool,
}

/// Who told that the user's keys went down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Teller {
    /// Whoever watches them in every program ([`crate::elsewhere`]).
    Watcher,
    /// The app's own window, which has the keyboard.
    Window,
}

/// Keys that went down while the last words were still being written: what they begin waits for those.
struct Next {
    to: To,
    /// When they went down, and when up again, if they did.
    pressed: Instant,
    let_go: Option<Instant>,
}

/// What the engine does, as far as it was heard of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Engine {
    /// Nothing is loaded.
    #[default]
    Asleep,
    /// The model is being loaded.
    Loading,
    /// The model is loaded, and runs on this (a graphics card, or the processor).
    Ready {
        /// Its name.
        device: String,
        /// It is a graphics card.
        graphics: bool,
    },
    /// It could not be loaded; why.
    Failed(String),
}

/// A download on its way.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fetching {
    /// How many bytes are there.
    pub done: u64,
    /// What was there when it (last) began, and when that was: how fast it goes.
    from: (u64, Instant),
}

impl Fetching {
    /// Seconds it takes yet for a model of `size` bytes, once that can be said.
    pub(super) fn left(&self, size: u64) -> Option<u64> {
        let (bytes, seconds) = (self.done.saturating_sub(self.from.0), self.from.1.elapsed().as_secs_f64());
        (seconds > 1.5 && bytes > 0)
            .then(|| (size.saturating_sub(self.done) as f64 * seconds / bytes as f64).ceil() as u64)
    }
}

/// What the app knows of speaking, and what is being said.
#[derive(Default)]
pub(super) struct SpeechView {
    now: Option<Dictating>,
    /// What begins once the words of that one are there.
    next: Option<Next>,
    take: u64,
    /// What to say of a dictation elsewhere that is over: a problem or not, the words, and since when.
    told: Option<(bool, String, Instant)>,
    /// The last text that was dictated.
    last: String,
    pub engine: Engine,
    /// It was seen to that this program had the model ready once ([`Shell::get_ready`]).
    readied: bool,
    /// Whether it was looked at what is there ([`Speak::Look`]).
    pub looked: bool,
    /// The models on this computer, by id.
    pub installed: Vec<&'static str>,
    /// Those whose download was begun, with how many bytes there are.
    pub begun: HashMap<&'static str, u64>,
    /// The downloads on their way, by the model's id.
    pub fetching: HashMap<&'static str, Fetching>,
    /// Why the last download of a model did not work.
    pub failed: HashMap<&'static str, String>,
    /// The microphones, by name.
    pub microphones: Vec<String>,
    /// What was dictated before.
    pub said: SaidBefore,
    /// How quick this computer was with the models that listened on it.
    pub paces: Paces,
    /// The models are being moved to another folder.
    pub moving: bool,
    /// Why dictating in other programs does not work here, or what it needs, if anything.
    pub trouble: Option<String>,
    /// The app was told that the user chooses their keys.
    choosing: bool,
    /// Who told last that the user's keys went down, and when.
    keys: Option<(Teller, Instant)>,
    /// The keys that dictate went down in the app's own window, which waits for their way up.
    held: bool,
    /// Since when another program has the keyboard, while one has.
    away: Option<Instant>,
    /// The text box that shows what is being said, as last drawn.
    shown_at: Option<Place>,
    /// A model is there to speak to, for a test: none is looked for on disk.
    #[cfg(test)]
    able: bool,
}

impl SpeechView {
    /// What was found of speaking, for a snapshot.
    #[cfg(test)]
    pub fn find(&mut self, installed: Vec<&'static str>, microphones: Vec<String>) {
        (self.installed, self.microphones, self.looked) = (installed, microphones, true);
    }

    /// A download that has `done` bytes, for a snapshot.
    #[cfg(test)]
    pub fn fetch(&mut self, model: &'static str, done: u64) {
        let began = Instant::now().checked_sub(Duration::from_secs(8)).unwrap_or_else(Instant::now);
        self.fetching.insert(model, Fetching { done, from: (0, began) });
    }
}

/// What is said right now, as it stands in the text box: what will not change any more, and what still may.
pub(super) struct Live {
    /// The words that will not change, with the space that sets them apart.
    pub sure: String,
    /// The words that still may.
    pub guess: String,
}

impl Shell {
    /// Whether there is a model to speak to.
    pub(super) fn can_speak(&self) -> bool {
        #[cfg(test)]
        if self.speech.able {
            return true;
        }
        self.config.speech.model_in_use().is_some()
    }

    /// Whether something is said, or being written down, for a text box of this window.
    pub fn speaking_here(&self) -> bool {
        self.speech.now.as_ref().is_some_and(|now| now.to.is_here())
    }

    /// Whether that is the message box.
    pub(super) fn speaking_to_the_box(&self) -> bool {
        self.speech.now.as_ref().is_some_and(|now| matches!(now.to, To::Box(_)))
    }

    /// Whether a dictation into another program goes on, from the keys going down until its words are
    /// there: Esc is this app's for that long, also while the words are written or the model is loaded, so
    /// that there is always a way out of it.
    pub fn dictating_elsewhere(&self) -> bool {
        self.speech.now.as_ref().is_some_and(|now| !now.to.is_here())
    }

    /// Whether what is said is out of the user's sight: for another program, or for a box of this window while
    /// they are in another one. The pill shows it then, and the clicks tell of it.
    fn speaks_unseen(&self) -> bool {
        self.speech.now.as_ref().is_some_and(|now| !now.to.is_here() || self.speech.away.is_some())
    }

    /// Whether the user dictates, into a text box of the app or another program: from when they begin until
    /// their words are there.
    pub fn dictating(&self) -> bool {
        self.speech.now.is_some()
    }

    /// Whether what other programs play is to be quiet right now: for as long as the microphone listens to
    /// a dictation, if the user wants that. `true`: paused where it can be, and not only lowered.
    pub fn quiets(&self) -> Option<bool> {
        let listens = self.speech.now.as_ref().is_some_and(|now| now.phase == Phase::Listening);
        match self.config.speech.quiet {
            Quiet::Stays => None,
            quiet => listens.then_some(quiet == Quiet::Pause),
        }
    }

    /// Another program wrote where the user types while they dictated: it very likely listens to their
    /// keys too, so that both wrote what was said. Nothing else shows that, so it is a notice, once.
    fn another_wrote(&mut self) {
        let keys = self.config.speech.shortcut.replace('+', " + ");
        let said = if keys.is_empty() {
            "Another program wrote while you dictated.".to_owned()
        } else {
            format!(
                "Another program wrote while you dictated. If it listens to {keys} too, give one of the two other keys."
            )
        };
        if self.warned.insert(said.clone()) {
            self.notify(said);
        }
    }

    /// Esc was pressed in the app's own window: a dictation into another program is forgotten, as it is
    /// when Esc is pressed there. Returns whether there was one, and the key was this.
    pub(super) fn escape_forgets(&mut self, actions: &mut Vec<Action>) -> bool {
        let forgets = self.dictating_elsewhere();
        if forgets {
            self.unsay(actions);
        }
        forgets
    }

    /// Opens the settings where a model is chosen.
    pub(super) fn choose_speech_model(&mut self) {
        let mut settings = Settings::new(Tab::Dictation);
        settings.choose_model();
        self.modal = Some(Modal::Settings(Box::new(settings)));
    }

    /// Looks at what there is for speaking as the app starts, if the user speaks to it at all: what they
    /// dictated before is there to paste again, and the settings know what is on disk.
    pub(super) fn look_at_speech(&mut self, actions: &mut Vec<Action>) {
        if self.can_speak() && !std::mem::replace(&mut self.speech.looked, true) {
            actions.push(Action::Speech(Speak::Look));
        }
    }

    /// Where what the user says goes, with this app in front (`focused`) or not: where they type. `None`
    /// where that is a box nothing is spoken into.
    fn spoken_to(&self, focused: bool) -> Option<To> {
        if !focused {
            return Some(To::Elsewhere);
        }
        match self.typing() {
            Typing::Message(owner) => Some(To::Box(owner)),
            Typing::Place(place) => Some(To::Place(place)),
            Typing::Nowhere => Some(To::Clipboard),
            Typing::Hidden => None,
        }
    }

    /// Says that nothing is spoken into the box the user is in.
    fn only_typed(&mut self) {
        let why = "Keys and secrets are not spoken: type or paste this one.";
        self.speech.told = Some((true, why.to_owned(), Instant::now()));
    }

    /// Says why dictating in other programs does not work here, if it does not.
    pub fn speech_trouble(&mut self, trouble: Option<String>) {
        self.speech.trouble = trouble;
    }

    /// Tells the app when the user starts or stops choosing their keys in the settings: every key is theirs
    /// to press meanwhile, wherever the settings went since.
    pub(super) fn follow_choosing(&mut self, actions: &mut Vec<Action>) {
        let choosing = matches!(&self.modal, Some(Modal::Settings(settings)) if settings.chooses_keys());
        if std::mem::replace(&mut self.speech.choosing, choosing) != choosing {
            actions.push(Action::Speech(Speak::Choose(choosing)));
        }
    }

    /// Starts to listen, for the message box or elsewhere; `pressed` is when the keys or the button went down.
    fn speak(&mut self, to: To, pressed: Instant, actions: &mut Vec<Action>) {
        if self.call.is_some() {
            return;
        }
        if !self.can_speak() {
            // What is open over the message box is not put away for it.
            if matches!(to, To::Box(_)) {
                self.choose_speech_model();
            } else {
                let why = "Choose a speech model in AtroxaBot's settings first.";
                self.speech.told = Some((true, why.to_owned(), Instant::now()));
            }
            return;
        }
        // The program that is dictated into will be asked what stands before its cursor. It hears of that
        // now already: one may need a moment before it can say.
        if to == To::Elsewhere && self.config.speech.paste {
            actions.push(Action::Speech(Speak::Expect));
        }
        self.speech.take += 1;
        self.speech.told = None;
        let now = Instant::now();
        self.speech.now = Some(Dictating {
            take: self.speech.take,
            to,
            phase: Phase::Listening,
            locked: false,
            pressed,
            locked_at: pressed,
            since: now,
            done: None,
            levels: Levels::new(),
            silent: false,
            sure: String::new(),
            guess: String::new(),
            send: false,
            by_mouse: false,
        });
        let settings = &self.config.speech;
        let listen = Listen { language: settings.language.clone(), words: settings.expected(), live: true };
        let tidier = self.config.connection(&settings.tidy).filter(tidy::can_tidy);
        let tidy = tidier.map(|connection| {
            // An account that names no model is given the quick one; an API has to be told.
            let model = if settings.tidy_model.is_empty() {
                self.quick_model(&connection)
            } else {
                settings.tidy_model.clone()
            };
            Box::new((connection, model, settings.expected()))
        });
        actions.push(Action::Speech(Speak::Start { listen, tidy }));
    }

    /// They are done; with `send`, the message goes off as soon as it is written.
    pub(super) fn spoken_out(&mut self, send: bool, actions: &mut Vec<Action>) {
        let Some(now) = &mut self.speech.now else { return };
        now.send |= send;
        if now.phase != Phase::Listening {
            return;
        }
        (now.phase, now.done) = (Phase::Writing, Some(Instant::now()));
        actions.push(Action::Speech(Speak::Stop));
        if self.speaks_unseen() {
            self.cue(Cue::Stop, actions);
        }
    }

    /// Forgets what is being said, and what was to begin after it. What was already written down and only
    /// waits to be tidied is kept as it was heard: that is done at once.
    pub(super) fn unsay(&mut self, actions: &mut Vec<Action>) {
        self.speech.next = None;
        let Some(now) = &mut self.speech.now else { return };
        if let Phase::Tidying(heard) = &mut now.phase {
            let heard = std::mem::take(heard);
            actions.push(Action::Speech(Speak::Cancel));
            self.deliver(&heard, actions);
            return;
        }
        let unseen = self.speaks_unseen();
        self.speech.now = None;
        actions.push(Action::Speech(Speak::Cancel));
        if unseen {
            self.cue(Cue::Cancel, actions);
        }
    }

    /// Forgets what is being said, also what was written down and only waits to be tidied: the user did
    /// something else instead of saying it.
    pub(super) fn say_nothing(&mut self, actions: &mut Vec<Action>) {
        self.speech.next = None;
        if self.speech.now.take().is_some() {
            actions.push(Action::Speech(Speak::Cancel));
        }
    }

    fn cue(&self, cue: Cue, actions: &mut Vec<Action>) {
        if self.config.speech.sounds {
            actions.push(Action::Speech(Speak::Cue(cue)));
        }
    }

    /// The keys or the button went down at `at`: they start, or end what a tap started.
    fn press_to_speak(&mut self, to: To, at: Instant, actions: &mut Vec<Action>) {
        match &self.speech.now {
            Some(now) if now.phase == Phase::Listening => {
                if now.locked && at.saturating_duration_since(now.locked_at) > TWICE {
                    self.spoken_out(false, actions);
                }
            }
            // The last words are still being written down: they go where they should first, and what these
            // keys begin waits for that rather than being lost.
            Some(_) => self.speech.next = Some(Next { to, pressed: at, let_go: None }),
            None => self.speak(to, at, actions),
        }
    }

    /// And up again at `at`: held, that was it; tapped, it goes on by itself.
    fn let_go_to_speak(&mut self, hands_free: bool, at: Instant, actions: &mut Vec<Action>) {
        // Of keys that wait for the last words, this is all there is to know until those are there.
        if let Some(next) = self.speech.next.as_mut().filter(|next| next.let_go.is_none()) {
            next.let_go = Some(at);
            return;
        }
        let Some(now) = self.speech.now.as_mut().filter(|now| now.phase == Phase::Listening && !now.locked) else {
            return;
        };
        if at.saturating_duration_since(now.pressed) >= TAP {
            self.spoken_out(false, actions);
        } else if hands_free {
            (now.locked, now.locked_at) = (true, at);
        } else {
            self.unsay(actions);
        }
    }

    /// The last words are there: what was pressed while they were written begins. Keys that are still down
    /// are listened to until they are let go of, and a tap goes on by itself. Keys held and let go of
    /// meanwhile were heard by nobody, which the pill says.
    fn speak_next(&mut self, actions: &mut Vec<Action>) {
        let Some(Next { to, pressed, let_go }) = self.speech.next.take() else { return };
        let tapped = let_go.map(|up| up.saturating_duration_since(pressed) < TAP);
        match tapped {
            None => self.speak(to, pressed, actions),
            Some(true) if self.config.speech.hands_free => {
                self.speak(to, pressed, actions);
                if let Some(now) = &mut self.speech.now {
                    (now.locked, now.locked_at) = (true, Instant::now());
                }
            }
            Some(true) => {}
            Some(false) => {
                if !matches!(to, To::Box(_)) {
                    let why = "Not heard: the words before it were still being written.";
                    self.speech.told = Some((true, why.to_owned(), Instant::now()));
                }
            }
        }
    }

    /// One of the user's dictation keys was pressed at `at`, in whatever program they are; `focused` when it
    /// is this one. With this app in front the keys are the microphone of the text box the user types in, the
    /// message box or any other (a question's answer, an agent's instructions, a name being changed): no
    /// pill, no sound, and the words stand at the caret. Anywhere else the words go where the user types.
    fn speech_key(&mut self, pressed: Pressed, at: Instant, focused: bool, actions: &mut Vec<Action>) {
        match pressed {
            Pressed::Down => {
                // While something is said, they end that, wherever the user is by now.
                let listens = self.speech.now.as_ref().is_some_and(|now| now.phase == Phase::Listening);
                match self.spoken_to(focused) {
                    Some(to) => self.press_to_speak(to, at, actions),
                    None if listens => self.press_to_speak(To::Clipboard, at, actions),
                    None => self.only_typed(),
                }
            }
            Pressed::Up => self.let_go_to_speak(self.config.speech.hands_free, at, actions),
            Pressed::Aborted | Pressed::Escape => self.unsay(actions),
            Pressed::Stays => self.goes_on(at),
            // A command has no key to hold: what it begins goes on until it is told to end.
            Pressed::Toggle | Pressed::Begin | Pressed::End => {
                let listening = self.speech.now.as_ref().is_some_and(|now| now.phase == Phase::Listening);
                if listening && pressed != Pressed::Begin {
                    self.spoken_out(false, actions);
                } else if self.speech.now.is_none() && pressed != Pressed::End {
                    let Some(to) = self.spoken_to(focused) else {
                        self.only_typed();
                        return;
                    };
                    self.speak(to, at, actions);
                    if let Some(now) = &mut self.speech.now {
                        (now.locked, now.locked_at) = (true, at);
                    }
                }
            }
            Pressed::Again => {
                let last = if self.speech.last.is_empty() {
                    self.speech.said.0.first().map(|said| said.text.clone()).unwrap_or_default()
                } else {
                    self.speech.last.clone()
                };
                if last.is_empty() {
                    self.speech.told = Some((true, "Nothing was dictated yet.".to_owned(), Instant::now()));
                } else {
                    match self.spoken_to(focused) {
                        Some(to) => self.put(&to, &last, false, actions),
                        None => self.only_typed(),
                    }
                }
            }
            Pressed::Written => self.another_wrote(),
            Pressed::Choosing(chord) => self.choosing_keys(chord),
            Pressed::Chosen(chord) => self.keys_chosen(chord, actions),
        }
    }

    /// Whether keys that went down at `at`, as `by` tells, were told of already by the other: both heard the
    /// same press, which is one. Otherwise `by` is who told of them.
    fn told_already(&mut self, by: Teller, at: Instant) -> bool {
        let told = |(other, when): (Teller, Instant)| other != by && at.saturating_duration_since(when) < SAME;
        let twice = self.speech.keys.is_some_and(told);
        if !twice {
            self.speech.keys = Some((by, at));
        }
        twice
    }

    /// Whoever watches the keys in every program tells what the user did with theirs.
    fn watched_key(&mut self, pressed: Pressed, at: Instant, focused: bool, actions: &mut Vec<Action>) {
        if matches!(pressed, Pressed::Down | Pressed::Again) && self.told_already(Teller::Watcher, at) {
            // The app's own window began it: who watches them everywhere says when they are let go of.
            self.speech.held = false;
            return;
        }
        self.speech_key(pressed, at, focused, actions);
    }

    /// A key of the app's own window went `down` or up at `at`, with `mods` down. With the app in front its
    /// keys work by themselves: where the system lets no program watch the keys of another, and where
    /// whoever watches them stopped hearing. Keys taken from every program never arrive here, so a press is
    /// heard once; should both hear one, it is one ([`SAME`]). Only once the user chose a model, as
    /// everywhere. Returns whether the key was one of the user's keys, and so nothing else's.
    pub(super) fn own_speech_key(
        &mut self,
        (key, down, repeat): (KeyCode, bool, bool),
        mods: ModifiersState,
        at: Instant,
        actions: &mut Vec<Action>,
    ) -> bool {
        if self.speech.choosing || !self.can_speak() {
            return false;
        }
        let settings = &self.config.speech;
        let (dictate, again) = (Chord::parse(&settings.shortcut), Chord::parse(&settings.again));
        if !down {
            // Letting go of any of them is letting go: of a modifier too, whose way up is everybody's.
            let ends = self.speech.held && dictate.is_none_or(|chord| chord.lets_go(key));
            if ends {
                self.speech.held = false;
                self.speech_key(Pressed::Up, at, true, actions);
            }
            return ends && dictate.is_some_and(|chord| chord.key == Some(key));
        }
        let pressed = match Chord::pressed(key, mods) {
            Some(chord) if Some(chord) == dictate => Pressed::Down,
            Some(chord) if Some(chord) == again => Pressed::Again,
            _ => return false,
        };
        if !repeat && !self.told_already(Teller::Window, at) {
            self.speech.held = pressed == Pressed::Down;
            self.speech_key(pressed, at, true, actions);
        }
        true
    }

    /// What the keys began goes on without them, until they are pressed again.
    fn goes_on(&mut self, at: Instant) {
        if let Some(now) = self.speech.now.as_mut().filter(|now| now.phase == Phase::Listening && !now.locked) {
            (now.locked, now.locked_at) = (true, at);
        }
    }

    /// The window no longer has the keyboard. The way up of keys that went down in it is not heard here any
    /// more: whoever speaks while they look at another program goes on speaking.
    pub fn lost_the_keyboard(&mut self) {
        let now = Instant::now();
        self.speech.away = Some(now);
        if std::mem::take(&mut self.speech.held) {
            self.goes_on(now);
        }
    }

    /// The window has the keyboard again.
    pub(super) fn has_the_keyboard(&mut self) {
        self.speech.away = None;
    }

    /// Who the message is for that is being said, by name.
    fn spoken_for(&self, to: &To) -> Option<&str> {
        let To::Box(owner) = to else { return None };
        // A session, or an agent whose next one it begins.
        let of = self.threads.get(owner).map(|thread| thread.session.agent.as_str());
        let agent = of.or_else(|| owner.split_once(':').map(|(_, agent)| agent))?;
        self.agents.iter().find(|known| known.id == agent).map(|agent| agent.name.as_str())
    }

    /// These keys are down while the user chooses theirs.
    fn choosing_keys(&mut self, chord: Chord) {
        if let Some(Modal::Settings(settings)) = &mut self.modal {
            settings.pressing(chord);
        }
    }

    /// The user pressed the keys they choose, or Esc for none.
    pub(super) fn keys_chosen(&mut self, chord: Option<Chord>, actions: &mut Vec<Action>) {
        if let Some(Modal::Settings(settings)) = &mut self.modal
            && settings.chosen(chord, &mut self.config.speech)
        {
            actions.push(Action::SaveConfig);
        }
    }

    /// Something came of speaking. `focused`: this window has the keyboard.
    pub fn speech_event(&mut self, event: SpeechEvent, focused: bool, actions: &mut Vec<Action>) {
        if focused {
            self.has_the_keyboard();
        } else {
            self.speech.away.get_or_insert_with(Instant::now);
        }
        match event {
            SpeechEvent::Dictation(event) => self.dictation_event(event, actions),
            SpeechEvent::Tidied { take, result } => {
                let Some(now) = self.speech.now.as_mut().filter(|now| now.take == take) else { return };
                let Phase::Tidying(heard) = &mut now.phase else { return };
                let heard = std::mem::take(heard);
                let text = match result {
                    // The line breaks around it were asked for.
                    Ok(tidied) => speech::framed(&heard, &tidied),
                    Err(why) => {
                        crate::log::error(format!("what was said could not be tidied: {why}"));
                        let said = format!("What you said could not be tidied: {why} It is written as it was heard.");
                        // Once is enough: it may go wrong every time.
                        if self.warned.insert(said.clone()) {
                            self.notify(said);
                        }
                        heard
                    }
                };
                self.deliver(&text, actions);
            }
            SpeechEvent::Found(found) => {
                let Found { installed, begun, microphones, said, paces } = *found;
                (self.speech.installed, self.speech.begun) = (installed, begun);
                (self.speech.microphones, self.speech.said) = (microphones, said);
                // What a model was measured at since the app started is newer than the file may be.
                if self.speech.paces.is_empty() {
                    self.speech.paces = paces;
                }
                self.get_ready(actions);
            }
            SpeechEvent::Fetched(model, how) => self.fetched(model, how, actions),
            SpeechEvent::Problem(text) => {
                self.speech.moving = false;
                self.notify(text);
            }
            SpeechEvent::Moved(folder) => {
                self.speech.moving = false;
                self.keep_models_in(&folder, actions);
            }
            SpeechEvent::FolderPicked(folder) => {
                let (Some(folder), Ok(now)) = (folder, self.config.speech.models_folder()) else { return };
                if folder == now {
                    return;
                }
                if self.speech.installed.is_empty() && self.speech.begun.is_empty() {
                    self.keep_models_in(&folder, actions);
                } else {
                    self.speech.moving = true;
                    self.speech.engine = Engine::Asleep;
                    actions.push(Action::Speech(Speak::TakeAlong { from: now, to: folder }));
                }
            }
            SpeechEvent::Keys(pressed, at) => self.watched_key(pressed, at, focused, actions),
            SpeechEvent::Pasted(result) => {
                self.speech.told = match result {
                    // A problem that was told meanwhile is another dictation's, and stays.
                    Ok(Pasted::There) => self.speech.told.take().filter(|(problem, ..)| *problem),
                    Ok(Pasted::Copied(why)) if why.is_empty() => Some((false, "Copied".to_owned(), Instant::now())),
                    Ok(Pasted::Copied(why)) => Some((false, why, Instant::now())),
                    Err(why) => Some((true, why, Instant::now())),
                };
            }
        }
    }

    /// The models are in `folder` from now on.
    fn keep_models_in(&mut self, folder: &std::path::Path, actions: &mut Vec<Action>) {
        let own = speech::Speech::default().models_folder().ok();
        let is_own = own.as_deref() == Some(folder);
        self.config.speech.folder = if is_own { String::new() } else { folder.display().to_string() };
        actions.push(Action::SaveConfig);
        actions.push(Action::Speech(Speak::Look));
    }

    /// A download of a model went on.
    fn fetched(&mut self, id: &'static str, how: Fetched, actions: &mut Vec<Action>) {
        let view = &mut self.speech;
        match how {
            Fetched::Bytes(done) => {
                let began = Fetching { done, from: (done, Instant::now()) };
                view.fetching.entry(id).or_insert(began).done = done;
            }
            Fetched::Paused => {
                if let Some(fetching) = view.fetching.remove(id) {
                    view.begun.insert(id, fetching.done);
                }
            }
            Fetched::Failed(why) => {
                if let Some(fetching) = view.fetching.remove(id) {
                    view.begun.insert(id, fetching.done);
                }
                view.failed.insert(id, why);
            }
            Fetched::Done => {
                view.fetching.remove(id);
                view.begun.remove(id);
                if !view.installed.contains(&id) {
                    view.installed.push(id);
                }
                // The first one is what listens; another one only once it is chosen.
                if !self.can_speak() || self.config.speech.model == id {
                    self.use_model(id, actions);
                }
            }
        }
    }

    /// Has the model `id` listen from now on, and loads it: the first time, a graphics card takes a while to
    /// get ready for it, which is better over before the user speaks.
    pub(super) fn use_model(&mut self, id: &str, actions: &mut Vec<Action>) {
        id.clone_into(&mut self.config.speech.model);
        self.speech.engine = Engine::Asleep;
        actions.push(Action::SaveConfig);
        actions.push(Action::Speech(Speak::Wake));
    }

    /// Starts to download `model`, or goes on with it.
    pub(super) fn fetch_model(&mut self, model: &'static SpeechModel, actions: &mut Vec<Action>) {
        let done = self.speech.begun.get(model.id).copied().unwrap_or_default();
        self.speech.failed.remove(model.id);
        self.speech.fetching.insert(model.id, Fetching { done, from: (done, Instant::now()) });
        actions.push(Action::Speech(Speak::Fetch(model)));
    }

    /// Deletes `model`. If it was what listened, another that hears the language takes over, if there is one.
    pub(super) fn remove_model(&mut self, model: &'static SpeechModel, actions: &mut Vec<Action>) {
        self.speech.installed.retain(|id| *id != model.id);
        self.speech.begun.remove(model.id);
        actions.push(Action::Speech(Speak::Remove(model)));
        if self.config.speech.model == model.id {
            self.speech.engine = Engine::Asleep;
            self.config.speech.model = self.best_installed().unwrap_or_default().to_owned();
            actions.push(Action::SaveConfig);
        }
    }

    /// The model on this computer that hears the language best.
    pub(super) fn best_installed(&self) -> Option<&'static str> {
        speech::models_for(&self.config.speech.language)
            .into_iter()
            .map(|model| model.id)
            .find(|id| self.speech.installed.contains(id))
    }

    /// The language that is spoken is another: so is the model that listens, if this one does not know it and
    /// another that is here does.
    pub(super) fn speak_language(&mut self, code: &str, actions: &mut Vec<Action>) {
        code.clone_into(&mut self.config.speech.language);
        actions.push(Action::SaveConfig);
        let knows = SpeechModel::by_id(&self.config.speech.model).is_some_and(|model| model.hears(code));
        if !knows && let Some(better) = self.best_installed() {
            self.use_model(better, actions);
        }
    }

    /// The engine found out how quick this computer is with the model, hearing silence as it loaded it or
    /// what was just `spoken`: its card says so from now on. With `first`, this program has the model ready
    /// for the first time, which is kept with it.
    fn paced(&mut self, took: u32, spoken: bool, first: bool, actions: &mut Vec<Action>) {
        let Engine::Ready { device, .. } = &self.speech.engine else { return };
        let settings = &self.config.speech;
        let pace = Pace { took, device: device.clone(), processor: settings.processor, spoken, ..Pace::default() };
        let measured = self.speech.paces.measured(&settings.model, pace);
        let first = first && self.speech.paces.ready(&settings.model, &crate::speech::program());
        if measured || first {
            actions.push(Action::Speech(Speak::Pace(self.speech.paces.clone())));
        }
    }

    /// Loads the user's model once in a program that never had it ready, as soon as it is known what was
    /// kept: a graphics driver does its work for a model once for every program, which takes it a third of
    /// a minute, and that is better over before the user speaks than under their first words. Only for a
    /// model they chose, once in a run, and never under a call, which hears with the model itself.
    fn get_ready(&mut self, actions: &mut Vec<Action>) {
        if self.speech.readied || self.call.is_some() || self.speech.now.is_some() || !self.can_speak() {
            return;
        }
        self.speech.readied = true;
        let model = &self.config.speech.model;
        let unknown =
            SpeechModel::by_id(model).is_some() && !self.speech.paces.was_ready(model, &crate::speech::program());
        if unknown && !matches!(self.speech.engine, Engine::Loading | Engine::Ready { .. }) {
            actions.push(Action::Speech(Speak::Wake));
        }
    }

    fn dictation_event(&mut self, event: DictationEvent, actions: &mut Vec<Action>) {
        let now = self.speech.now.as_mut();
        match event {
            DictationEvent::Loading => self.speech.engine = Engine::Loading,
            DictationEvent::Ready { device, graphics, pace } => {
                self.speech.engine = Engine::Ready { device, graphics };
                self.paced(pace, false, true, actions);
            }
            DictationEvent::Pace(pace) => self.paced(pace, true, false, actions),
            DictationEvent::Asleep => {
                // That it did not work is worth more than that it sleeps.
                if !matches!(self.speech.engine, Engine::Failed(_)) {
                    self.speech.engine = Engine::Asleep;
                }
            }
            DictationEvent::Listening => {
                if now.is_some_and(|now| !now.to.is_here()) {
                    self.cue(Cue::Start, actions);
                }
            }
            DictationEvent::Level(level) => {
                if let Some(now) = now {
                    now.silent &= level <= 0.0;
                    now.levels.push(level);
                }
            }
            DictationEvent::Muted => {
                if let Some(now) = now {
                    now.silent = true;
                }
            }
            DictationEvent::Partial { sure, guess } => {
                if let Some(now) = now {
                    (now.sure, now.guess) = (sure, guess);
                }
            }
            DictationEvent::Ended(why) => {
                if let Some(now) = now {
                    (now.phase, now.done) = (Phase::Writing, Some(Instant::now()));
                    self.notify(why);
                }
            }
            DictationEvent::Said(text) => {
                let Some(now) = now.filter(|now| !matches!(now.phase, Phase::Tidying(_))) else { return };
                let text = speech::finish(&text, &self.config.speech);
                let tidied = self.config.connection(&self.config.speech.tidy).is_some_and(|c| tidy::can_tidy(&c));
                // A line break alone is nothing to tidy.
                if !text.trim().is_empty() && tidied {
                    // What is there so far stays in view, as it was heard.
                    (now.sure, now.guess) = (String::new(), text.clone());
                    now.phase = Phase::Tidying(text.clone());
                    actions.push(Action::Speech(Speak::Tidy { take: now.take, text }));
                } else {
                    // Whoever was made ready to tidy it is not needed.
                    if tidied {
                        actions.push(Action::Speech(Speak::Cancel));
                    }
                    self.deliver(&text, actions);
                }
            }
            DictationEvent::Failed(why) => {
                self.speech.engine = Engine::Failed(why.clone());
                // Nothing begins after what did not work.
                self.speech.next = None;
                let Some(now) = self.speech.now.take() else { return };
                actions.push(Action::Speech(Speak::Cancel));
                // A notice would be under whatever is open over the message box.
                if matches!(now.to, To::Box(_)) {
                    self.notify(why);
                } else {
                    self.speech.told = Some((true, why, Instant::now()));
                }
            }
        }
    }

    /// Puts what was said where it goes, and begins what was pressed while it was written.
    fn deliver(&mut self, text: &str, actions: &mut Vec<Action>) {
        self.land(text, actions);
        self.speak_next(actions);
    }

    /// Puts what was said where it goes.
    fn land(&mut self, text: &str, actions: &mut Vec<Action>) {
        let Some(now) = self.speech.now.take() else { return };
        if !text.is_empty() {
            text.clone_into(&mut self.speech.last);
            let days = self.config.speech.history;
            if days > 0 {
                self.speech.said.add(text, days);
                actions.push(Action::Speech(Speak::Keep(text.to_owned(), days)));
            }
        }
        // Begun in another program and ended in this one: it goes where they type by now, like anywhere else,
        // and this app is never pasted into.
        let to = match &now.to {
            To::Elsewhere if self.speech.away.is_none() => self.spoken_to(true).unwrap_or(To::Clipboard),
            to => to.clone(),
        };
        self.put(&to, text, self.config.speech.space, actions);
        // Out of their sight, the pill says where it went.
        if to.is_here() && self.speech.away.is_some() && !text.is_empty() {
            let said = match self.spoken_for(&to) {
                Some(name) => format!("In your message to {name}"),
                None => "Written in AtroxaBot".to_owned(),
            };
            self.speech.told = Some((false, said, Instant::now()));
        }
        // Only what the user looks at goes off.
        match &now.to {
            To::Box(owner) if now.send && self.draft_owner().as_deref() == Some(owner) => {
                let (text, files) = self.take_draft();
                if !text.trim().is_empty() || !files.is_empty() {
                    self.send(&text, false, files, actions);
                }
            }
            To::Place(place @ Place::Answer { .. }) if now.send && self.typing() == Typing::Place(place.clone()) => {
                self.give_answer(actions);
            }
            To::Place(place @ Place::Title(_)) if now.send && self.typing() == Typing::Place(place.clone()) => {
                self.finish_rename(true, actions);
            }
            _ => {}
        }
    }

    /// Puts `text` where `to` says; in another program followed by a `space`.
    fn put(&mut self, to: &To, text: &str, space: bool, actions: &mut Vec<Action>) {
        if text.is_empty() {
            return;
        }
        match to {
            To::Box(owner) => self.composer.dictated(owner, text, &self.config.speech),
            To::Place(place) if self.say_into(place, text, actions) => {}
            To::Elsewhere => {
                let paste = self.config.speech.paste;
                actions.push(Action::Speech(Speak::Paste { text: text.to_owned(), paste, space }));
            }
            // Its box is gone, or there was none: the words are not.
            To::Place(_) | To::Clipboard => {
                actions.push(Action::Speech(Speak::Paste { text: text.to_owned(), paste: false, space: false }));
            }
        }
    }

    /// Enter on the question that waits: on to the next one, or, with every one answered, the answers go.
    fn give_answer(&mut self, actions: &mut Vec<Action>) {
        let Some((_, ask)) = self.facing_ask() else { return };
        let verdict = self.question.as_mut().and_then(|form| form.advance(&ask.input));
        if let Some(verdict) = verdict {
            self.question = None;
            self.decide(verdict, actions);
        }
    }

    /// Enter or Esc while something is said for a text box of this window. Returns whether the key was taken.
    pub(super) fn speaking_key(&mut self, enter: bool, escape: bool, actions: &mut Vec<Action>) -> bool {
        if !self.speaking_here() {
            return false;
        }
        if enter {
            self.spoken_out(true, actions);
        } else if escape {
            self.unsay(actions);
        }
        enter || escape
    }

    /// The user looks at another session, or types in another box, or calls: what they said belongs where
    /// they began.
    pub(super) fn follow_speaker(&mut self, actions: &mut Vec<Action>) {
        let Some(Dictating { to, phase: Phase::Listening, .. }) = &self.speech.now else { return };
        let left = match to {
            To::Box(owner) => self.draft_owner().as_deref() != Some(owner),
            To::Place(place) => self.typing() != Typing::Place(place.clone()),
            To::Elsewhere | To::Clipboard => return,
        };
        if left || self.call.is_some() {
            self.spoken_out(false, actions);
        }
    }

    /// What is being said right now for the message box that shows.
    pub(super) fn live_words(&self) -> Option<Live> {
        let now = self.speech.now.as_ref().filter(|now| matches!(now.to, To::Box(_)))?;
        let (sure, guess) = standing(self.composer.before_the_caret(), &now.sure, &now.guess, &self.config.speech);
        (!sure.is_empty() || !guess.is_empty()).then_some(Live { sure, guess })
    }

    /// Has the text box that is spoken to show what is heard this frame, and no other one.
    pub(super) fn show_heard(&mut self, ui: &Ui, actions: &mut Vec<Action>) {
        // Begun with the mouse, on the message box's microphone: it is let go of here.
        let spoken = |now: &&mut Dictating| matches!(now.to, To::Place(_));
        if let Some(now) = self.speech.now.as_mut().filter(spoken)
            && now.by_mouse
            && !ui.down
        {
            now.by_mouse = false;
            self.let_go_to_speak(true, Instant::now(), actions);
        }
        if let Some(before) = self.speech.shown_at.take()
            && let Some(editor) = self.box_at(&before)
        {
            editor.heard = None;
        }
        let Some(Dictating { to: To::Place(place), phase, levels, sure, guess, silent, .. }) = &self.speech.now else {
            return;
        };
        let listening = *phase == Phase::Listening;
        let heard = Heard {
            sure: sure.clone(),
            guess: guess.clone(),
            bars: levels.bars.iter().rev().take(heard::BARS).rev().copied().collect(),
            moving: levels.on_its_way(),
            listening,
            hint: match phase {
                Phase::Listening if *silent => "Nothing comes from your microphone. Is it muted?",
                Phase::Listening => "Listening",
                Phase::Writing if self.speech.engine == Engine::Loading => "Getting the model ready",
                Phase::Writing => "Writing",
                Phase::Tidying(_) => "Tidying",
            },
        };
        let (place, how) = (place.clone(), self.config.speech.clone());
        if let Some(editor) = self.box_at(&place) {
            let before = &editor.text()[..editor.selection().start];
            let (sure, guess) = standing(before, &heard.sure, &heard.guess, &how);
            editor.heard = Some(Heard { sure, guess, ..heard });
            self.speech.shown_at = Some(place);
        }
    }

    /// The microphone in the message box, at `rect`: held, it listens until it is let go of; clicked, until
    /// it is clicked again.
    pub(super) fn draw_microphone(&mut self, p: &mut Painter, ui: &mut Ui, rect: Rect, actions: &mut Vec<Action>) {
        // An icon button, with a glyph of an even size: it stands in the very middle of its box, beside the
        // disc of the arrow, which shows where the middle is.
        let t = p.theme;
        let hovered = ui.hovered(rect);
        let hover = ui.anim(id("microphone-lit"), f32::from(u8::from(hovered)));
        p.rect(rect, fade(t.hover, hover), theme::RADIUS_SM);
        icon::draw(p, icon::MIC, (rect.x + 15.0, rect.y + 15.0), 16.0, mix(t.text_muted, t.text, hover));
        if hovered {
            ui.cursor = winit::window::CursorIcon::Pointer;
        }
        let keys = &self.config.speech.shortcut;
        ui.tip(id("microphone"), rect, || {
            let keys = keys.replace('+', " + ");
            Tip::text(if keys.is_empty() { "Speak".to_owned() } else { format!("Speak · {keys}") })
        });
        // Words that are still being written are not the mouse's to follow with more: nothing would say when
        // it let go of them.
        let free = self.speech.now.as_ref().is_none_or(|now| now.phase == Phase::Listening);
        if ui.pressed && ui.hovered(rect) && free {
            // While a question waits, what is typed is its answer: so is what is said.
            let to = match self.typing() {
                Typing::Place(place @ Place::Answer { .. }) => Some(To::Place(place)),
                Typing::Hidden => None,
                _ => self.draft_owner().map(To::Box),
            };
            match to {
                Some(to) => self.press_to_speak(to, Instant::now(), actions),
                None => self.only_typed(),
            }
            if let Some(now) = &mut self.speech.now {
                now.by_mouse = true;
            }
        }
    }

    /// What stands under the text of the message box `card` while something is said: what forgets it, the
    /// sound as it comes in, and what ends it. `y` is the top of the row.
    pub(super) fn draw_listening(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (card, y): (Rect, f32),
        actions: &mut Vec<Action>,
    ) {
        let t = p.theme;
        let Some(now) = &self.speech.now else { return };
        let listening = now.phase == Phase::Listening;
        let loading = self.speech.engine == Engine::Loading;
        // The button it was pressed on is gone from under the mouse: it is let go of here, and that click is
        // nothing else's.
        if now.by_mouse && !ui.down {
            self.let_go_to_speak(true, Instant::now(), actions);
            ui.released = false;
        }
        let Some(now) = &mut self.speech.now else { return };
        now.by_mouse &= ui.down;
        let now = &*now;

        let cancel = Rect::new(card.x + 8.0, y, 30.0, 30.0);
        let send = Rect::new(card.right() - 39.0, y, 30.0, 30.0);
        let done = Rect::new(send.x - 36.0, y, 30.0, 30.0);
        let mid = y + 15.0;
        let passed = now.since.elapsed().as_secs();
        let words = match &now.phase {
            Phase::Listening if now.silent => "Nothing comes from your microphone. Is it muted?".to_owned(),
            Phase::Listening => format!("{}:{:02}", passed / 60, passed % 60),
            Phase::Writing if loading => "Getting the model ready".to_owned(),
            Phase::Writing => "Writing".to_owned(),
            Phase::Tidying(_) => "Tidying".to_owned(),
        };
        let label = p.layout(&words, theme::SMALL, None);
        let right = if listening { done.x - 10.0 } else { send.x - 10.0 };
        let label_w = if listening && !now.silent { label.width().max(30.0) } else { label.width() };
        let ink = if now.silent && listening { t.text } else { t.text_muted };
        p.text(&label, right - label.width(), mid - label.height() * 0.5, ink);
        let sound = Rect::new(cancel.right() + 10.0, y, right - label_w - 14.0 - cancel.right() - 10.0, 30.0);
        let moving = if listening && !ui.still { now.levels.on_its_way() } else { 1.0 };
        draw_sound(p, sound, &now.levels.bars, moving, if listening { 1.0 } else { 0.35 });
        ui.animating |= listening && !ui.still;
        if !listening {
            // Somebody works on it: a light goes along under the sound.
            if let Some(time) = ui.motion() {
                sweep(p, sound, time);
                ui.animating = true;
            }
        }

        let (tells, tidying) = (self.config.speech.hands_free, matches!(now.phase, Phase::Tidying(_)));
        let forget = icon_button(p, ui, cancel, icon::X, true);
        let keep = if tidying { "Keep it as it was heard · Esc" } else { "Forget it · Esc" };
        ui.tip(id("unsay"), cancel, || Tip::text(keep));
        let mut finish = false;
        if listening {
            finish = icon_button(p, ui, done, icon::CHECK, true);
            ui.tip(id("said"), done, || Tip::text(if tells { "Done: write it down" } else { "Done" }));
        }
        let hovered = ui.hovered(send);
        let hover = ui.anim(id("send-said"), f32::from(u8::from(hovered)));
        p.pressable(send, t.accent, 15.0, hover);
        icon::draw(p, icon::ARROW_UP, (send.x + 15.0, mid), 18.0, t.on_accent);
        ui.tip(id("send-said"), send, || Tip::text("Done and send · Enter"));
        if hovered {
            ui.cursor = winit::window::CursorIcon::Pointer;
        }
        if forget {
            self.unsay(actions);
        } else if finish || (hovered && ui.clicked(send)) {
            self.spoken_out(!finish, actions);
        }
    }

    /// What the pill over the other programs shows, while the user dictates in one of them or something is to
    /// be told of it.
    pub fn pill(&self) -> Option<Pill> {
        // Words that take their time: what goes on, and that Esc is the way out of it.
        let waits = |now: &Dictating| now.done.is_some_and(|done| done.elapsed() >= WAITS);
        // A text box of this app shows what it hears itself. Only what is in the way is told here too.
        let away = self.speech.away;
        let tells = |now: &&Dictating| match &now.to {
            _ if away.is_some() => true,
            To::Elsewhere | To::Clipboard => true,
            To::Place(_) => (now.silent && now.phase == Phase::Listening) || waits(now),
            To::Box(_) => false,
        };
        if let Some(now) = self.speech.now.as_ref().filter(tells) {
            let listening = now.phase == Phase::Listening;
            let waited = waits(now);
            let waits = |what: &str, out: &str| if waited { format!("{what}, {out}") } else { what.to_owned() };
            let hint = match &now.phase {
                Phase::Listening if now.silent => "Nothing comes from your microphone. Is it muted?".to_owned(),
                Phase::Listening if now.to.is_here() => {
                    let who = self.spoken_for(&now.to).map(|name| format!(", for {name}")).unwrap_or_default();
                    format!("Still listening{who}")
                }
                Phase::Listening if now.locked && now.since.elapsed() < Duration::from_secs(6) => {
                    format!("{} to finish, Esc to cancel", self.config.speech.shortcut.replace('+', " + "))
                }
                Phase::Listening => String::new(),
                Phase::Writing if self.speech.engine == Engine::Loading => {
                    waits("Getting the model ready", "Esc to cancel")
                }
                Phase::Writing => waits("Writing", "Esc to cancel"),
                Phase::Tidying(_) => waits("Tidying", "Esc to keep it as heard"),
            };
            // What this window shows itself is not shown twice, and who just left it is told that it goes on.
            let words = !now.to.is_here() || away.is_some_and(|left| left.elapsed() >= STAYS);
            return Some(Pill {
                mode: if listening { Mode::Listening } else { Mode::Working },
                levels: now.levels.bars.iter().rev().take(40).rev().copied().collect(),
                on_its_way: if listening {
                    now.levels.on_its_way()
                } else {
                    (now.since.elapsed().as_secs_f32() * 0.8).fract()
                },
                sure: if words { now.sure.clone() } else { String::new() },
                guess: if words { now.guess.clone() } else { String::new() },
                hint,
            });
        }
        let (problem, text, since) = self.speech.told.as_ref()?;
        (since.elapsed() < TOLD).then(|| Pill {
            mode: if *problem { Mode::Problem } else { Mode::Done },
            hint: text.clone(),
            ..Pill::default()
        })
    }

    /// Puts the shell in the middle of a dictation, for a snapshot: where to, what was heard, and how long
    /// ago it began.
    #[cfg(test)]
    pub(super) fn speak_for_a_picture(&mut self, (sure, guess): (&str, &str), phase: u8) {
        // The question's card is made as it is first drawn.
        if let Some((session, ask)) = self.facing_ask() {
            self.asks_question(&session, &ask);
        }
        let began = Instant::now().checked_sub(Duration::from_secs(7)).unwrap_or_else(Instant::now);
        let mut levels = Levels::new();
        levels.bars = (0..BARS)
            .map(|at| {
                let at = at as f32;
                ((at * 0.9).sin() * 0.5 + (at * 0.37).sin() * 0.5).abs() * ((at * 0.11).sin() * 0.45 + 0.5)
            })
            .collect();
        self.speech.now = Some(Dictating {
            take: 1,
            to: self.spoken_to(true).unwrap_or(To::Clipboard),
            phase: match phase {
                0 => Phase::Listening,
                1 => Phase::Writing,
                _ => Phase::Tidying(String::new()),
            },
            locked: true,
            pressed: began,
            locked_at: began,
            since: began,
            done: (phase != 0).then(Instant::now),
            levels,
            silent: false,
            sure: sure.to_owned(),
            guess: guess.to_owned(),
            send: false,
            by_mouse: false,
        });
    }
}

#[cfg(test)]
pub(super) mod tests {
    use atroxabot_core::{Agent, Config};

    use super::*;

    /// The user's keys do `pressed`, now.
    fn keys(pressed: Pressed) -> SpeechEvent {
        SpeechEvent::Keys(pressed, Instant::now())
    }

    /// The sounds `shell` asked for since `actions` was last emptied.
    fn cues(actions: &mut Vec<Action>) -> Vec<Cue> {
        let asked = actions.drain(..).filter_map(|action| match action {
            Action::Speech(Speak::Cue(cue)) => Some(cue),
            _ => None,
        });
        asked.collect()
    }

    #[test]
    fn dictating_in_another_program_clicks_as_it_starts_ends_and_is_forgotten() {
        // With nobody to talk to and nothing open, nothing here is typed in.
        let mut shell = Shell::new(Config::default(), Vec::new(), Vec::new());
        shell.modal = None;
        assert!(shell.config.speech.sounds, "the sounds are on until they are turned off");
        let mut actions = Vec::new();
        let mut tell = |shell: &mut Shell, event: SpeechEvent| {
            shell.speech_event(event, false, &mut actions);
            cues(&mut actions)
        };
        let listening = || SpeechEvent::Dictation(DictationEvent::Listening);

        // The click falls when the microphone is open, not when the keys go down: from then on they are heard.
        shell.speak_for_a_picture(("", ""), 0);
        assert!(shell.dictating_elsewhere());
        assert_eq!(tell(&mut shell, listening()), [Cue::Start]);
        // The keys again: that was it.
        assert_eq!(tell(&mut shell, keys(Pressed::Down)), [Cue::Stop]);
        assert_eq!(shell.pill().map(|pill| pill.mode), Some(Mode::Working), "the words are being written");
        // Esc forgets what is being said.
        shell.speak_for_a_picture(("", ""), 0);
        assert_eq!(tell(&mut shell, listening()), [Cue::Start]);
        assert_eq!(tell(&mut shell, keys(Pressed::Escape)), [Cue::Cancel]);
        assert!(shell.speech.now.is_none());
        // A microphone that opens for nobody says nothing.
        assert_eq!(tell(&mut shell, listening()), []);

        // Turned off in the settings, none of them is played.
        shell.config.speech.sounds = false;
        shell.speak_for_a_picture(("", ""), 0);
        assert_eq!(tell(&mut shell, listening()), []);
        assert_eq!(tell(&mut shell, keys(Pressed::Down)), []);
        shell.speak_for_a_picture(("", ""), 0);
        assert_eq!(tell(&mut shell, keys(Pressed::Escape)), []);
    }

    #[test]
    fn the_message_box_shows_that_it_listens_and_makes_no_sound() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        shell.start(&mut Vec::new());
        let mut actions = Vec::new();
        shell.speak_for_a_picture(("", ""), 0);
        assert!(shell.speaking_here());
        shell.speech_event(SpeechEvent::Dictation(DictationEvent::Listening), true, &mut actions);
        shell.speech_event(keys(Pressed::Down), true, &mut actions);
        assert!(actions.iter().any(|action| matches!(action, Action::Speech(Speak::Stop))), "it did end");
        assert_eq!(cues(&mut actions), []);
    }

    /// A shell with an agent whose message box shows, a speech model to speak to, and a moment to count from.
    pub fn speaker() -> (Shell, Instant) {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        shell.start(&mut Vec::new());
        shell.speech.able = true;
        (shell, Instant::now())
    }

    /// The user's keys do `pressed`, `ms` milliseconds after `from`, with this app in front or not. Returns
    /// what the app is asked to do about speaking.
    pub fn key(shell: &mut Shell, pressed: Pressed, (from, ms): (Instant, u64), focused: bool) -> Vec<String> {
        let mut actions = Vec::new();
        let event = SpeechEvent::Keys(pressed, from + Duration::from_millis(ms));
        shell.speech_event(event, focused, &mut actions);
        asked(&actions)
    }

    /// The engine has written down `text`.
    pub fn said(shell: &mut Shell, text: &str) -> Vec<String> {
        let mut actions = Vec::new();
        let event = SpeechEvent::Dictation(DictationEvent::Said(text.to_owned()));
        shell.speech_event(event, false, &mut actions);
        asked(&actions)
    }

    /// What `actions` ask of speaking, by name: starting, stopping, forgetting and pasting.
    pub fn asked(actions: &[Action]) -> Vec<String> {
        let name = |action: &Action| match action {
            Action::Speech(Speak::Start { .. }) => Some("start".to_owned()),
            Action::Speech(Speak::Stop) => Some("stop".to_owned()),
            Action::Speech(Speak::Cancel) => Some("cancel".to_owned()),
            Action::Speech(Speak::Paste { text, .. }) => Some(format!("paste {text}")),
            _ => None,
        };
        actions.iter().filter_map(name).collect()
    }

    #[test]
    fn a_program_that_never_had_the_model_ready_loads_it_once_as_it_starts() {
        const MODEL: &str = "parakeet-unified-en";
        let wakes =
            |actions: &[Action]| actions.iter().filter(|action| matches!(action, Action::Speech(Speak::Wake))).count();
        let found = |paces: &Paces| SpeechEvent::Found(Box::new(Found { paces: paces.clone(), ..Found::default() }));
        let ready = || {
            let ready = DictationEvent::Ready { device: "RTX 4060".to_owned(), graphics: true, pace: 0 };
            SpeechEvent::Dictation(ready)
        };
        let kept = |actions: &[Action]| {
            actions.iter().rev().find_map(|action| match action {
                Action::Speech(Speak::Pace(paces)) => Some(paces.clone()),
                _ => None,
            })
        };
        let me = crate::speech::program();
        assert!(me.starts_with(env!("CARGO_PKG_VERSION")) && me.len() > env!("CARGO_PKG_VERSION").len() + 1);

        // What was kept says nothing of this program: the model is loaded, once, however often it is looked.
        let (mut shell, _) = speaker();
        MODEL.clone_into(&mut shell.config.speech.model);
        let mut actions = Vec::new();
        shell.speech_event(found(&Paces::default()), true, &mut actions);
        assert_eq!(wakes(&actions), 1);
        shell.speech_event(found(&Paces::default()), true, &mut actions);
        assert_eq!(wakes(&actions), 1, "once in a run");
        // It is ready: that is kept, though nothing was measured, and not kept again the next time.
        actions.clear();
        shell.speech_event(ready(), true, &mut actions);
        let paces = kept(&actions).expect("kept");
        assert!(paces.was_ready(MODEL, &me));
        actions.clear();
        shell.speech_event(ready(), true, &mut actions);
        assert_eq!(kept(&actions), None, "nothing new");

        // The next start knows, and loads nothing before somebody speaks.
        let (mut next, _) = speaker();
        MODEL.clone_into(&mut next.config.speech.model);
        actions.clear();
        next.speech_event(found(&paces), true, &mut actions);
        assert_eq!(wakes(&actions), 0);

        // Kept by another program (another place, another version), it is this one's turn.
        let mut others = Paces::default();
        assert!(others.ready(MODEL, "0.0.1 C:\\Elsewhere\\AtroxaBot.exe"));
        let (mut moved, _) = speaker();
        MODEL.clone_into(&mut moved.config.speech.model);
        moved.speech_event(found(&others), true, &mut actions);
        assert_eq!(wakes(&actions), 1);

        // Nobody chose a model, or the one that was chosen is not on this computer: nothing is loaded,
        // whatever is found.
        let mut silent = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        actions.clear();
        silent.speech_event(found(&Paces::default()), true, &mut actions);
        assert_eq!(wakes(&actions), 0);
        let mut absent = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        MODEL.clone_into(&mut absent.config.speech.model);
        absent.config.speech.folder = std::env::temp_dir().join("atroxabot-no-models-here").display().to_string();
        assert!(!absent.can_speak());
        absent.speech_event(found(&Paces::default()), true, &mut actions);
        assert_eq!(wakes(&actions), 0);

        // While they dictate it is being loaded for them already: nothing more is asked.
        let (mut busy, t) = speaker();
        MODEL.clone_into(&mut busy.config.speech.model);
        key(&mut busy, Pressed::Down, (t, 0), true);
        actions.clear();
        busy.speech_event(found(&Paces::default()), true, &mut actions);
        assert_eq!(wakes(&actions), 0);
    }

    #[test]
    fn another_program_that_wrote_while_they_dictated_is_said_once() {
        let (mut shell, t) = speaker();
        assert!(!shell.dictating());
        assert_eq!(key(&mut shell, Pressed::Down, (t, 0), true), ["start"]);
        assert!(shell.dictating(), "whoever watches the keys is told so");
        // Another program pastes into the message box meanwhile: it listens too.
        assert_eq!(key(&mut shell, Pressed::Written, (t, 2_000), true), [] as [&str; 0]);
        let notice = "Another program wrote while you dictated. If it listens to Ctrl + Space too, give one of the \
                      two other keys.";
        assert_eq!(shell.notices, [notice]);
        // Nothing of the dictation changes: its words land as ever.
        assert!(shell.speaking_here());
        assert_eq!(key(&mut shell, Pressed::Up, (t, 2_500), true), ["stop"]);
        said(&mut shell, "So do we always search ourselves?");
        assert_eq!(shell.composer.editor.text(), "So do we always search ourselves?");
        assert!(!shell.dictating());

        // Said once in a run: put away, it does not come back with the next dictation.
        shell.notices.clear();
        key(&mut shell, Pressed::Down, (t, 9_000), false);
        key(&mut shell, Pressed::Written, (t, 9_500), false);
        assert!(shell.notices.is_empty());

        // With no keys to name, it names none.
        let (mut keyless, t) = speaker();
        keyless.config.speech.shortcut.clear();
        key(&mut keyless, Pressed::Written, (t, 0), true);
        assert_eq!(keyless.notices, ["Another program wrote while you dictated."]);
    }

    #[test]
    fn with_the_app_in_front_the_keys_are_the_microphone_of_the_message_box() {
        let (mut shell, t) = speaker();
        // Held: the box listens, with no pill and no sound, until they are let go of.
        assert_eq!(key(&mut shell, Pressed::Down, (t, 0), true), ["start"]);
        assert!(shell.speaking_here() && !shell.dictating_elsewhere() && shell.pill().is_none());
        assert_eq!(key(&mut shell, Pressed::Up, (t, 900), true), ["stop"]);
        assert_eq!(said(&mut shell, "Rename the parser"), [] as [&str; 0], "nothing is pasted, and nothing sent");
        assert_eq!(shell.composer.editor.text(), "Rename the parser");
        assert!(shell.speech.now.is_none());
        // Tapped: it goes on by itself, and the keys again end it.
        assert_eq!(key(&mut shell, Pressed::Down, (t, 2_000), true), ["start"]);
        assert_eq!(key(&mut shell, Pressed::Up, (t, 2_100), true), [] as [&str; 0]);
        assert!(shell.speaking_here(), "it listens on");
        assert_eq!(key(&mut shell, Pressed::Down, (t, 5_000), true), ["stop"]);
        said(&mut shell, "");

        // In another program, or with something else of this app open, the words go where the user types.
        assert_eq!(key(&mut shell, Pressed::Down, (t, 6_000), false), ["start"]);
        assert!(shell.dictating_elsewhere() && !shell.speaking_here() && shell.pill().is_some());
        key(&mut shell, Pressed::Escape, (t, 6_500), false);
        shell.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::Dictation))));
        assert_eq!(key(&mut shell, Pressed::Down, (t, 7_000), true), ["start"]);
        assert!(shell.dictating_elsewhere(), "the settings are open: there is no message box to speak to");
    }

    #[test]
    fn a_tap_is_told_from_a_hold_by_when_the_keys_went_down_and_up() {
        // The app hears of both a moment later, as when it was busy drawing: that changes nothing.
        let (mut shell, t) = speaker();
        key(&mut shell, Pressed::Down, (t, 0), false);
        std::thread::sleep(TAP + Duration::from_millis(60));
        assert_eq!(key(&mut shell, Pressed::Up, (t, 120), false), [] as [&str; 0], "a tap: it listens on");
        let now = shell.speech.now.as_ref().expect("it listens");
        assert!(now.locked && now.phase == Phase::Listening);
        // And keys held for longer than a tap were held, however soon the app heard of it.
        let (mut shell, t) = speaker();
        key(&mut shell, Pressed::Down, (t, 0), false);
        assert_eq!(key(&mut shell, Pressed::Up, (t, 600), false), ["stop"]);
    }

    #[test]
    fn whoever_was_to_tidy_a_dictation_is_let_go_when_nothing_was_said() {
        let (mut shell, t) = speaker();
        atroxabot_core::Connection::CLAUDE_AGENT.clone_into(&mut shell.config.speech.tidy);
        let dictate = |shell: &mut Shell, ms: u64| {
            key(shell, Pressed::Down, (t, ms), false);
            key(shell, Pressed::Up, (t, ms + 500), false);
        };
        dictate(&mut shell, 0);
        assert_eq!(said(&mut shell, ""), ["cancel"]);
        // Before the next one begins, which has its own.
        dictate(&mut shell, 1_000);
        assert_eq!(key(&mut shell, Pressed::Down, (t, 2_000), false), [] as [&str; 0], "it waits its turn");
        assert_eq!(said(&mut shell, ""), ["cancel", "start"]);
    }

    #[test]
    fn esc_forgets_a_dictation_at_any_moment_until_its_words_are_there() {
        let (mut shell, t) = speaker();
        // The keys were let go of, and the words are waited for: the model may still be loading.
        key(&mut shell, Pressed::Down, (t, 0), false);
        key(&mut shell, Pressed::Up, (t, 500), false);
        shell.speech_event(SpeechEvent::Dictation(DictationEvent::Loading), false, &mut Vec::new());
        assert!(shell.dictating_elsewhere(), "Esc is still the app's: that is the way out");
        let pill = shell.pill().expect("it shows");
        assert_eq!((pill.mode, pill.hint.as_str()), (Mode::Working, "Getting the model ready"));
        // After a while it says how to give up on them.
        let earlier = Instant::now().checked_sub(WAITS).expect("the computer runs for longer than that");
        shell.speech.now.as_mut().expect("it waits").done = Some(earlier);
        assert_eq!(shell.pill().expect("it shows").hint, "Getting the model ready, Esc to cancel");
        assert_eq!(key(&mut shell, Pressed::Escape, (t, 4_000), false), ["cancel"]);
        assert!(shell.speech.now.is_none() && !shell.dictating_elsewhere() && shell.pill().is_none());
        // Words that come after all are nobody's.
        assert_eq!(said(&mut shell, "too late"), [] as [&str; 0]);

        // Esc in the app's own window does the same, where no key of another program is watched.
        key(&mut shell, Pressed::Down, (t, 5_000), false);
        key(&mut shell, Pressed::Up, (t, 5_600), false);
        let mut actions = Vec::new();
        assert!(shell.escape_forgets(&mut actions));
        assert_eq!(asked(&actions), ["cancel"]);
        assert!(shell.speech.now.is_none());
        assert!(!shell.escape_forgets(&mut actions), "with nothing dictated elsewhere, Esc is whatever else it is");
        // What is said to the message box is the box's to forget, with its own Esc.
        key(&mut shell, Pressed::Down, (t, 7_000), true);
        assert!(!shell.escape_forgets(&mut actions) && shell.speaking_here());
    }

    #[test]
    fn keys_pressed_while_the_last_words_are_written_begin_when_those_are_there() {
        // Still held when the words are there: they are listened to until they are let go of.
        let (mut shell, t) = speaker();
        key(&mut shell, Pressed::Down, (t, 0), false);
        assert_eq!(key(&mut shell, Pressed::Up, (t, 800), false), ["stop"]);
        assert_eq!(key(&mut shell, Pressed::Down, (t, 900), false), [] as [&str; 0], "the first is not disturbed");
        assert_eq!(said(&mut shell, "one"), ["paste one", "start"]);
        assert!(shell.speech.now.as_ref().is_some_and(|now| now.phase == Phase::Listening && !now.locked));
        assert_eq!(key(&mut shell, Pressed::Up, (t, 2_400), false), ["stop"]);
        assert_eq!(said(&mut shell, "two"), ["paste two"]);
        assert!(shell.speech.now.is_none() && shell.speech.next.is_none());

        // Tapped meanwhile: it begins, and goes on by itself.
        key(&mut shell, Pressed::Down, (t, 3_000), false);
        key(&mut shell, Pressed::Up, (t, 3_800), false);
        key(&mut shell, Pressed::Down, (t, 3_900), false);
        assert_eq!(key(&mut shell, Pressed::Up, (t, 4_000), false), [] as [&str; 0]);
        assert_eq!(said(&mut shell, ""), ["start"]);
        assert!(shell.speech.now.as_ref().is_some_and(|now| now.locked));
        key(&mut shell, Pressed::Escape, (t, 5_000), false);

        // Held and let go of meanwhile: nobody heard it, and the pill says so rather than nothing.
        key(&mut shell, Pressed::Down, (t, 6_000), false);
        key(&mut shell, Pressed::Up, (t, 6_800), false);
        key(&mut shell, Pressed::Down, (t, 6_900), false);
        key(&mut shell, Pressed::Up, (t, 7_900), false);
        assert_eq!(said(&mut shell, "three"), ["paste three"]);
        let pill = shell.pill().expect("it says so");
        assert_eq!((pill.mode, pill.hint.contains("Not heard")), (Mode::Problem, true));
        // That the first words were typed where they belong does not take that away.
        shell.speech_event(SpeechEvent::Pasted(Ok(Pasted::There)), false, &mut Vec::new());
        assert!(shell.pill().is_some());

        // Esc forgets what waits along with what is written.
        key(&mut shell, Pressed::Down, (t, 9_000), false);
        key(&mut shell, Pressed::Up, (t, 9_800), false);
        key(&mut shell, Pressed::Down, (t, 9_900), false);
        assert_eq!(key(&mut shell, Pressed::Escape, (t, 10_000), false), ["cancel"]);
        assert_eq!(said(&mut shell, "four"), [] as [&str; 0]);
        assert!(shell.speech.now.is_none() && shell.speech.next.is_none());
    }

    /// A key of the app's own window goes `down` or up, `ms` milliseconds after `from`, with Ctrl down or
    /// not once it did. Returns whether the key was taken, and what the app is asked to do about speaking.
    fn own(
        shell: &mut Shell,
        (key, down): (KeyCode, bool),
        ctrl: bool,
        (from, ms): (Instant, u64),
    ) -> (bool, Vec<String>) {
        let mut actions = Vec::new();
        let mods = if ctrl { ModifiersState::CONTROL } else { ModifiersState::empty() };
        let at = from + Duration::from_millis(ms);
        let taken = shell.own_speech_key((key, down, false), mods, at, &mut actions);
        (taken, asked(&actions))
    }

    #[test]
    fn the_apps_own_window_hears_its_keys_where_nobody_watches_them() {
        const NOTHING: Vec<String> = Vec::new();
        let (space, ctrl) = (KeyCode::Space, KeyCode::ControlLeft);
        let (mut shell, t) = speaker();
        assert_eq!(shell.config.speech.shortcut, "Ctrl+Space");

        // Held in the window: the message box listens until one of them is let go of, here the modifier.
        assert_eq!(own(&mut shell, (ctrl, true), true, (t, 0)), (false, NOTHING), "Ctrl alone is everybody's");
        assert_eq!(own(&mut shell, (space, true), true, (t, 10)), (true, vec!["start".to_owned()]));
        assert!(shell.speaking_here() && shell.pill().is_none());
        let mut actions = Vec::new();
        let repeat = shell.own_speech_key((space, true, true), ModifiersState::CONTROL, t, &mut actions);
        assert!(repeat && actions.is_empty(), "a key that repeats types no spaces and begins nothing");
        assert_eq!(own(&mut shell, (ctrl, false), false, (t, 900)), (false, vec!["stop".to_owned()]));
        assert_eq!(own(&mut shell, (space, false), false, (t, 950)), (false, NOTHING), "they were let go of already");
        said(&mut shell, "From the window");
        assert_eq!(shell.composer.editor.text(), "From the window");

        // Tapped: it goes on by itself until they are pressed again.
        assert_eq!(own(&mut shell, (space, true), true, (t, 2_000)).1, ["start"]);
        assert_eq!(own(&mut shell, (space, false), true, (t, 2_100)), (true, NOTHING), "the key's way up is theirs");
        assert!(shell.speech.now.as_ref().is_some_and(|now| now.locked));
        assert_eq!(own(&mut shell, (space, true), true, (t, 4_000)).1, ["stop"]);
        own(&mut shell, (space, false), true, (t, 4_100));
        said(&mut shell, "");
        assert!(shell.speech.now.is_none());

        // Other keys are not theirs: a space, and Ctrl with another key.
        assert_eq!(own(&mut shell, (space, true), false, (t, 5_000)), (false, NOTHING));
        assert_eq!(own(&mut shell, (KeyCode::KeyK, true), true, (t, 5_100)), (false, NOTHING));

        // The window loses the keyboard while they are held: their way up will not be heard, and it goes on.
        own(&mut shell, (space, true), true, (t, 6_000));
        assert!(shell.speech.held);
        shell.lost_the_keyboard();
        assert!(!shell.speech.held && shell.speech.now.as_ref().is_some_and(|now| now.locked));
        own(&mut shell, (space, true), true, (t, 9_000));
        said(&mut shell, "");

        // Nothing of it before a model was chosen, nor while the user chooses their keys, nor with no keys.
        shell.speech.choosing = true;
        assert_eq!(own(&mut shell, (space, true), true, (t, 10_000)), (false, NOTHING));
        shell.speech.choosing = false;
        shell.config.speech.shortcut.clear();
        assert_eq!(own(&mut shell, (space, true), true, (t, 10_100)), (false, NOTHING));
        shell.config.speech.shortcut = "Ctrl+Space".to_owned();
        shell.speech.able = false;
        assert_eq!(own(&mut shell, (space, true), true, (t, 10_200)), (false, NOTHING));
        assert!(shell.modal.is_none(), "and no settings open by themselves");
    }

    #[test]
    fn who_speaks_and_switches_windows_goes_on_speaking() {
        let (mut shell, t) = speaker();
        let partial = |shell: &mut Shell, words: &str| {
            let heard = DictationEvent::Partial { sure: words.to_owned(), guess: String::new() };
            shell.speech_event(SpeechEvent::Dictation(heard), false, &mut Vec::new());
        };
        // Tapped in the message box, and off to another program: the pill shows there that it goes on.
        key(&mut shell, Pressed::Down, (t, 0), true);
        key(&mut shell, Pressed::Up, (t, 100), true);
        assert!(shell.pill().is_none());
        shell.lost_the_keyboard();
        partial(&mut shell, "Look at this");
        let pill = shell.pill().expect("it shows");
        assert_eq!((pill.mode, pill.hint.as_str()), (Mode::Listening, "Still listening, for Scout"));
        assert_eq!(pill.sure, "", "first that it listens, then the words");
        shell.speech.away = Instant::now().checked_sub(STAYS);
        assert_eq!(shell.pill().expect("it shows").sure, "Look at this");
        assert!(!shell.dictating_elsewhere(), "Esc is the other program's: it takes nothing the user said");
        // Back again, the box shows it itself.
        shell.has_the_keyboard();
        assert!(shell.pill().is_none() && shell.speaking_here());

        // Ended over there: the words are where they were begun, which the pill says.
        shell.lost_the_keyboard();
        assert_eq!(key(&mut shell, Pressed::Down, (t, 9_000), false), ["stop"]);
        assert_eq!(said(&mut shell, "Look at this."), [] as [&str; 0], "nothing is pasted over there");
        assert_eq!(shell.composer.editor.text(), "Look at this.");
        let pill = shell.pill().expect("it says so");
        assert_eq!((pill.mode, pill.hint.as_str()), (Mode::Done, "In your message to Scout"));

        // Held while they switch: it goes on without the keys.
        key(&mut shell, Pressed::Down, (t, 20_000), true);
        key(&mut shell, Pressed::Stays, (t, 22_000), true);
        assert!(shell.speech.now.as_ref().is_some_and(|now| now.locked && now.phase == Phase::Listening));
        key(&mut shell, Pressed::Escape, (t, 23_000), true);

        // The other way round: begun in another program and ended in this one, whose box takes the words.
        key(&mut shell, Pressed::Down, (t, 30_000), false);
        key(&mut shell, Pressed::Up, (t, 30_100), false);
        assert_eq!(key(&mut shell, Pressed::Down, (t, 34_000), true), ["stop"]);
        let mut actions = Vec::new();
        let event = SpeechEvent::Dictation(DictationEvent::Said("And at that.".to_owned()));
        shell.speech_event(event, true, &mut actions);
        assert_eq!(asked(&actions), [] as [&str; 0], "this app is never pasted into");
        assert_eq!(shell.composer.editor.text(), "Look at this. And at that.");
    }

    #[test]
    fn a_picture_that_is_pasted_does_not_end_what_is_being_said() {
        let (mut shell, t) = speaker();
        key(&mut shell, Pressed::Down, (t, 0), true);
        key(&mut shell, Pressed::Up, (t, 100), true);
        shell.files_picked(vec!["C:/shot.png".into()]);
        shell.follow_speaker(&mut Vec::new());
        assert!(shell.speech.now.as_ref().is_some_and(|now| now.locked && now.phase == Phase::Listening));
        assert_eq!(key(&mut shell, Pressed::Down, (t, 4_000), true), ["stop"]);
        said(&mut shell, "What is wrong here?");
        let (text, files) = shell.take_draft();
        assert_eq!((text.as_str(), files.len()), ("What is wrong here?", 1), "both go with the message");
    }

    #[test]
    fn a_press_that_the_window_and_the_watcher_both_heard_is_one() {
        let space = KeyCode::Space;
        // The watcher first: the window's is the same press, and ends nothing a tap began.
        let (mut shell, t) = speaker();
        key(&mut shell, Pressed::Down, (t, 0), true);
        key(&mut shell, Pressed::Up, (t, 100), true);
        assert!(shell.speech.now.as_ref().is_some_and(|now| now.locked));
        assert_eq!(key(&mut shell, Pressed::Down, (t, 3_000), true), ["stop"]);
        assert_eq!(own(&mut shell, (space, true), true, (t, 3_004)), (true, Vec::new()), "taken, and nothing more");
        assert!(shell.speech.next.is_none() && !shell.speech.held, "nothing waits to begin after it");
        said(&mut shell, "");
        assert!(shell.speech.now.is_none());

        // The window first: the watcher says when they are let go of, and the window's way up is nothing.
        assert_eq!(own(&mut shell, (space, true), true, (t, 5_000)).1, ["start"]);
        assert_eq!(key(&mut shell, Pressed::Down, (t, 5_003), true), [] as [&str; 0]);
        assert!(!shell.speech.held);
        assert_eq!(key(&mut shell, Pressed::Up, (t, 5_900), true), ["stop"]);
        assert_eq!(own(&mut shell, (space, false), true, (t, 5_903)), (false, Vec::new()));
        // Pressed again later, it is a press of its own.
        said(&mut shell, "");
        assert_eq!(key(&mut shell, Pressed::Down, (t, 8_000), true), ["start"]);
    }
}
