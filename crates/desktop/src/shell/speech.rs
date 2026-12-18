//! Speaking instead of typing: where the words go (the message box, or whatever program the user types in),
//! what the keys and the microphone button do, and what shows meanwhile. The settings' page is `voice.rs`;
//! what needs a thread or a device is the app's ([`crate::speech`]).
//!
//! The rules:
//!
//! * **The user sends, nobody else.** What was said lands in the message box. It goes off only when they press
//!   Enter or the arrow, also while it is still being written down.
//! * **Hold, or tap.** Keys (or the button) held down listen until they are let go of; tapped, until they are
//!   pressed again. Esc forgets it.
//! * **Nothing said is lost.** Words that cannot be put where they should go are on the clipboard, and what
//!   was said last can be had again.
//! * **Words go where they were meant to.** Looking at another session ends the dictation, and its words go
//!   to the session it was begun in.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use atroxabot_core::speech::{self, Pace, Paces, SaidBefore, SpeechModel, tidy};
use atroxabot_voice::hear::Listen;
use atroxabot_voice::{Cue, DictationEvent};

use super::settings::{Settings, Tab};
use super::{Modal, Shell};
use crate::app::Action;
use crate::elsewhere::{Chord, Pasted, Pressed};
use crate::paint::{Painter, Rect, fade, mix};
use crate::pill::{Mode, Pill};
use crate::speech::{Fetched, Found, Speak, SpeechEvent};
use crate::theme;
use crate::tip::Tip;
use crate::ui::{Ui, icon, icon_button, id};

/// Keys held for less than this were tapped.
const TAP: Duration = Duration::from_millis(350);
/// Pressed again this soon after a tap, they were tapped twice: that too means to go on listening.
const TWICE: Duration = Duration::from_millis(400);
/// How long a bar of the sound lasts.
const BAR: Duration = Duration::from_millis(66);
/// How many of them are kept: more than the message box is wide.
const BARS: usize = 160;
/// A bar's width, and from one to the next.
const BAR_W: f32 = 2.5;
const BAR_STEP: f32 = 5.0;
/// How long the pill says what became of a dictation that did not simply land where the user types.
const TOLD: Duration = Duration::from_millis(3_800);

/// Where what is said goes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum To {
    /// The message box, for this owner of what is written ([`super::composer::next_of`]).
    Box(String),
    /// Wherever the user types, in another program.
    Elsewhere,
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
    take: u64,
    /// What to say of a dictation elsewhere that is over: a problem or not, the words, and since when.
    told: Option<(bool, String, Instant)>,
    /// The last text that was dictated.
    last: String,
    pub engine: Engine,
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

/// What is said right now, as it stands in the message box: the text that comes before it to fit what is
/// there, what will not change any more, and what still may.
pub(super) struct Live {
    /// The words that will not change, with the space that sets them apart.
    pub sure: String,
    /// The words that still may.
    pub guess: String,
}

impl Shell {
    /// Whether there is a model to speak to.
    pub(super) fn can_speak(&self) -> bool {
        self.config.speech.model_in_use().is_some()
    }

    /// Whether something is said, or being written down, for the message box that shows.
    pub fn speaking_here(&self) -> bool {
        self.speech.now.as_ref().is_some_and(|now| now.to != To::Elsewhere)
    }

    /// Whether the user dictates in another program right now: Esc is then this app's.
    pub fn speaking_elsewhere(&self) -> bool {
        self.speech.now.as_ref().is_some_and(|now| now.to == To::Elsewhere && now.phase == Phase::Listening)
    }

    /// Opens the settings where a model is chosen.
    pub(super) fn choose_speech_model(&mut self) {
        let mut settings = Settings::new(Tab::Voice);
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

    /// Whether the message box is what the user works in.
    fn in_the_box(&self) -> bool {
        self.modal.is_none()
            && self.renaming.is_none()
            && self.call.is_none()
            && !self.answering()
            && self.agent.is_some()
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

    /// Starts to listen, for the message box or elsewhere.
    fn speak(&mut self, to: To, actions: &mut Vec<Action>) {
        if self.call.is_some() {
            return;
        }
        if !self.can_speak() {
            if to == To::Elsewhere {
                let why = "Choose a speech model in AtroxaBot's settings first.";
                self.speech.told = Some((true, why.to_owned(), Instant::now()));
            } else {
                self.choose_speech_model();
            }
            return;
        }
        self.speech.take += 1;
        self.speech.told = None;
        let now = Instant::now();
        self.speech.now = Some(Dictating {
            take: self.speech.take,
            to,
            phase: Phase::Listening,
            locked: false,
            pressed: now,
            locked_at: now,
            since: now,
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
    fn spoken_out(&mut self, send: bool, actions: &mut Vec<Action>) {
        let Some(now) = &mut self.speech.now else { return };
        now.send |= send;
        if now.phase != Phase::Listening {
            return;
        }
        now.phase = Phase::Writing;
        let elsewhere = now.to == To::Elsewhere;
        actions.push(Action::Speech(Speak::Stop));
        if elsewhere {
            self.cue(Cue::Stop, actions);
        }
    }

    /// Forgets what is being said. What was already written down and only waits to be tidied is kept as it
    /// was heard: that is done at once.
    pub(super) fn unsay(&mut self, actions: &mut Vec<Action>) {
        let Some(now) = &mut self.speech.now else { return };
        if let Phase::Tidying(heard) = &mut now.phase {
            let heard = std::mem::take(heard);
            actions.push(Action::Speech(Speak::Cancel));
            self.deliver(&heard, actions);
            return;
        }
        let elsewhere = now.to == To::Elsewhere;
        self.speech.now = None;
        actions.push(Action::Speech(Speak::Cancel));
        if elsewhere {
            self.cue(Cue::Cancel, actions);
        }
    }

    fn cue(&self, cue: Cue, actions: &mut Vec<Action>) {
        if self.config.speech.sounds {
            actions.push(Action::Speech(Speak::Cue(cue)));
        }
    }

    /// The keys or the button went down: they start, or end what a tap started.
    fn press_to_speak(&mut self, to: To, actions: &mut Vec<Action>) {
        match &self.speech.now {
            Some(now) if now.phase == Phase::Listening => {
                if now.locked && now.locked_at.elapsed() > TWICE {
                    self.spoken_out(false, actions);
                }
            }
            // The last words are still being written down: they go where they should before the next.
            Some(_) => {}
            None => self.speak(to, actions),
        }
    }

    /// And up again: held, that was it; tapped, it goes on by itself.
    fn let_go_to_speak(&mut self, hands_free: bool, actions: &mut Vec<Action>) {
        let Some(now) = self.speech.now.as_mut().filter(|now| now.phase == Phase::Listening && !now.locked) else {
            return;
        };
        if now.pressed.elapsed() >= TAP {
            self.spoken_out(false, actions);
        } else if hands_free {
            (now.locked, now.locked_at) = (true, Instant::now());
        } else {
            self.unsay(actions);
        }
    }

    /// One of the user's dictation keys was pressed, in whatever program they are; `focused` when it is this
    /// one.
    fn speech_key(&mut self, pressed: Pressed, focused: bool, actions: &mut Vec<Action>) {
        match pressed {
            Pressed::Down => {
                let to = match (focused && self.in_the_box(), self.draft_owner()) {
                    (true, Some(owner)) => To::Box(owner),
                    _ => To::Elsewhere,
                };
                self.press_to_speak(to, actions);
            }
            Pressed::Up => self.let_go_to_speak(self.config.speech.hands_free, actions),
            Pressed::Aborted | Pressed::Escape => self.unsay(actions),
            // A command has no key to hold: what it begins goes on until it is told to end.
            Pressed::Toggle | Pressed::Begin | Pressed::End => {
                let listening = self.speech.now.as_ref().is_some_and(|now| now.phase == Phase::Listening);
                if listening && pressed != Pressed::Begin {
                    self.spoken_out(false, actions);
                } else if self.speech.now.is_none() && pressed != Pressed::End {
                    self.speak(To::Elsewhere, actions);
                    if let Some(now) = &mut self.speech.now {
                        (now.locked, now.locked_at) = (true, Instant::now());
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
                    actions.push(Action::Speech(Speak::Paste { text: last, paste: true }));
                }
            }
            Pressed::Choosing(chord) => self.choosing_keys(chord),
            Pressed::Chosen(chord) => self.keys_chosen(chord, actions),
        }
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
        match event {
            SpeechEvent::Dictation(event) => self.dictation_event(event, actions),
            SpeechEvent::Tidied { take, result } => {
                let Some(now) = self.speech.now.as_mut().filter(|now| now.take == take) else { return };
                let Phase::Tidying(heard) = &mut now.phase else { return };
                let heard = std::mem::take(heard);
                let text = result.unwrap_or_else(|why| {
                    crate::log::error(format!("what was said could not be tidied: {why}"));
                    let said = format!("What you said could not be tidied: {why} It is written as it was heard.");
                    // Once is enough: it may go wrong every time.
                    if self.warned.insert(said.clone()) {
                        self.notify(said);
                    }
                    heard
                });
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
            SpeechEvent::Keys(pressed) => self.speech_key(pressed, focused, actions),
            SpeechEvent::Pasted(result) => {
                self.speech.told = match result {
                    Ok(Pasted::There) => None,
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
    /// what was just `spoken`: its card says so from now on.
    fn paced(&mut self, took: u32, spoken: bool, actions: &mut Vec<Action>) {
        let Engine::Ready { device, .. } = &self.speech.engine else { return };
        let settings = &self.config.speech;
        let pace = Pace { took, device: device.clone(), processor: settings.processor, spoken };
        if self.speech.paces.measured(&settings.model, pace) {
            actions.push(Action::Speech(Speak::Pace(self.speech.paces.clone())));
        }
    }

    fn dictation_event(&mut self, event: DictationEvent, actions: &mut Vec<Action>) {
        let now = self.speech.now.as_mut();
        match event {
            DictationEvent::Loading => self.speech.engine = Engine::Loading,
            DictationEvent::Ready { device, graphics, pace } => {
                self.speech.engine = Engine::Ready { device, graphics };
                self.paced(pace, false, actions);
            }
            DictationEvent::Pace(pace) => self.paced(pace, true, actions),
            DictationEvent::Asleep => {
                // That it did not work is worth more than that it sleeps.
                if !matches!(self.speech.engine, Engine::Failed(_)) {
                    self.speech.engine = Engine::Asleep;
                }
            }
            DictationEvent::Listening => {
                if now.is_some_and(|now| now.to == To::Elsewhere) {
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
                    now.phase = Phase::Writing;
                    self.notify(why);
                }
            }
            DictationEvent::Said(text) => {
                let Some(now) = now.filter(|now| !matches!(now.phase, Phase::Tidying(_))) else { return };
                let text = speech::finish(&text, &self.config.speech);
                let tidied = self.config.connection(&self.config.speech.tidy).is_some_and(|c| tidy::can_tidy(&c));
                if !text.is_empty() && tidied {
                    // What is there so far stays in view, as it was heard.
                    (now.sure, now.guess) = (String::new(), text.clone());
                    now.phase = Phase::Tidying(text.clone());
                    actions.push(Action::Speech(Speak::Tidy { take: now.take, text }));
                } else {
                    self.deliver(&text, actions);
                }
            }
            DictationEvent::Failed(why) => {
                self.speech.engine = Engine::Failed(why.clone());
                let Some(now) = self.speech.now.take() else { return };
                actions.push(Action::Speech(Speak::Cancel));
                if now.to == To::Elsewhere {
                    self.speech.told = Some((true, why, Instant::now()));
                } else {
                    self.notify(why);
                }
            }
        }
    }

    /// Puts what was said where it goes.
    fn deliver(&mut self, text: &str, actions: &mut Vec<Action>) {
        let Some(now) = self.speech.now.take() else { return };
        if !text.is_empty() {
            text.clone_into(&mut self.speech.last);
            let days = self.config.speech.history;
            if days > 0 {
                self.speech.said.add(text, days);
                actions.push(Action::Speech(Speak::Keep(text.to_owned(), days)));
            }
        }
        match now.to {
            To::Elsewhere if text.is_empty() => {}
            To::Elsewhere => {
                let spaced = if self.config.speech.space { format!("{text} ") } else { text.to_owned() };
                let paste = self.config.speech.paste;
                actions.push(Action::Speech(Speak::Paste { text: spaced, paste }));
            }
            To::Box(owner) => {
                self.composer.dictated(&owner, text);
                // Only what the user looks at goes off.
                if now.send && self.draft_owner().as_deref() == Some(&owner) {
                    let (text, files) = self.take_draft();
                    if !text.trim().is_empty() || !files.is_empty() {
                        self.send(&text, false, files, actions);
                    }
                }
            }
        }
    }

    /// Enter or Esc while something is said for the message box. Returns whether the key was taken.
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

    /// The user looks at another session, or calls: what they said belongs where they began.
    pub(super) fn follow_speaker(&mut self, actions: &mut Vec<Action>) {
        let Some(Dictating { to: To::Box(owner), phase: Phase::Listening, .. }) = &self.speech.now else { return };
        let left = self.draft_owner().as_deref() != Some(owner);
        if left || self.call.is_some() {
            self.spoken_out(false, actions);
        }
    }

    /// What is being said right now for the message box that shows.
    pub(super) fn live_words(&self) -> Option<Live> {
        let now = self.speech.now.as_ref().filter(|now| now.to != To::Elsewhere)?;
        let first = if now.sure.is_empty() { now.guess.trim_start() } else { now.sure.as_str() };
        let before = speech::after(self.composer.before_the_caret(), first);
        let guess = if now.sure.is_empty() { first } else { now.guess.as_str() };
        // The space before the first word is there with it.
        if now.sure.is_empty() {
            return (!first.is_empty()).then(|| Live { sure: String::new(), guess: format!("{before}{guess}") });
        }
        Some(Live { sure: format!("{before}{}", now.sure), guess: guess.to_owned() })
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
        if ui.pressed && ui.hovered(rect) {
            let to = self.draft_owner().map(To::Box);
            if let Some(to) = to {
                self.press_to_speak(to, actions);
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
            self.let_go_to_speak(true, actions);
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
        p.rect(send, fade(t.accent, 1.0 - 0.12 * hover), 15.0);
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
        if let Some(now) = self.speech.now.as_ref().filter(|now| now.to == To::Elsewhere) {
            let listening = now.phase == Phase::Listening;
            let hint = match &now.phase {
                Phase::Listening if now.silent => "Nothing comes from your microphone. Is it muted?".to_owned(),
                Phase::Listening if now.locked && now.since.elapsed() < Duration::from_secs(6) => {
                    format!("{} to finish, Esc to cancel", self.config.speech.shortcut.replace('+', " + "))
                }
                Phase::Writing if self.speech.engine == Engine::Loading => "Getting the model ready".to_owned(),
                Phase::Tidying(_) => "Tidying".to_owned(),
                _ => String::new(),
            };
            return Some(Pill {
                mode: if listening { Mode::Listening } else { Mode::Working },
                levels: now.levels.bars.iter().rev().take(40).rev().copied().collect(),
                on_its_way: if listening {
                    now.levels.on_its_way()
                } else {
                    (now.since.elapsed().as_secs_f32() * 0.8).fract()
                },
                sure: now.sure.clone(),
                guess: now.guess.clone(),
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
            to: self.draft_owner().map_or(To::Elsewhere, To::Box),
            phase: match phase {
                0 => Phase::Listening,
                1 => Phase::Writing,
                _ => Phase::Tidying(String::new()),
            },
            locked: true,
            pressed: began,
            locked_at: began,
            since: began,
            levels,
            silent: false,
            sure: sure.to_owned(),
            guess: guess.to_owned(),
            send: false,
            by_mouse: false,
        });
    }
}

/// Draws how loud it was, the newest at the right end of `area`, the next one `moving` (`0..=1`) on its way
/// in. What lies further back than there is sound is a row of dots.
fn draw_sound(p: &mut Painter, area: Rect, bars: &VecDeque<f32>, moving: f32, strength: f32) {
    if area.w < 20.0 {
        return;
    }
    let t = p.theme;
    let clip = p.push_clip(area);
    let (mid, shown) = (area.y + area.h * 0.5, (area.w / BAR_STEP) as usize + 2);
    for back in 0..shown {
        let x = area.right() - BAR_W - (back as f32 + moving - 1.0) * BAR_STEP;
        let level = bars.len().checked_sub(back + 1).map_or(0.0, |at| bars[at]);
        let h = BAR_W + level * (area.h - 6.0 - BAR_W);
        // It comes from the dark at the left.
        let edge = ((x - area.x) / 56.0).clamp(0.0, 1.0);
        let ink = mix(t.text_faint, t.text, (level * 1.6).min(1.0));
        p.rect(Rect::new(x, mid - h * 0.5, BAR_W, h), fade(ink, edge * strength), BAR_W * 0.5);
    }
    p.set_clip(clip);
}

/// A light that goes along `area` again and again.
fn sweep(p: &mut Painter, area: Rect, time: f32) {
    let t = p.theme;
    let clip = p.push_clip(area);
    let (mid, shown) = (area.y + area.h * 0.5, (area.w / BAR_STEP) as usize + 1);
    let light = (time * 0.75).fract() * 1.4 - 0.2;
    for at in 0..shown {
        let x = area.x + at as f32 * BAR_STEP;
        let near = 1.0 - (((x - area.x) / area.w - light).abs() / 0.14).min(1.0);
        if near > 0.0 {
            p.rect(Rect::new(x, mid - BAR_W * 0.5, BAR_W, BAR_W), fade(t.text, near * near), BAR_W * 0.5);
        }
    }
    p.set_clip(clip);
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{Agent, Config};

    use super::*;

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
        let mut shell = Shell::new(Config::default(), Vec::new(), Vec::new());
        assert!(shell.config.speech.sounds, "the sounds are on until they are turned off");
        let mut actions = Vec::new();
        let mut tell = |shell: &mut Shell, event: SpeechEvent| {
            shell.speech_event(event, false, &mut actions);
            cues(&mut actions)
        };
        let listening = || SpeechEvent::Dictation(DictationEvent::Listening);

        // The click falls when the microphone is open, not when the keys go down: from then on they are heard.
        shell.speak_for_a_picture(("", ""), 0);
        assert!(shell.speaking_elsewhere());
        assert_eq!(tell(&mut shell, listening()), [Cue::Start]);
        // The keys again: that was it.
        assert_eq!(tell(&mut shell, SpeechEvent::Keys(Pressed::Down)), [Cue::Stop]);
        assert!(!shell.speaking_elsewhere());
        // Esc forgets what is being said.
        shell.speak_for_a_picture(("", ""), 0);
        assert_eq!(tell(&mut shell, listening()), [Cue::Start]);
        assert_eq!(tell(&mut shell, SpeechEvent::Keys(Pressed::Escape)), [Cue::Cancel]);
        assert!(shell.speech.now.is_none());
        // A microphone that opens for nobody says nothing.
        assert_eq!(tell(&mut shell, listening()), []);

        // Turned off in the settings, none of them is played.
        shell.config.speech.sounds = false;
        shell.speak_for_a_picture(("", ""), 0);
        assert_eq!(tell(&mut shell, listening()), []);
        assert_eq!(tell(&mut shell, SpeechEvent::Keys(Pressed::Down)), []);
        shell.speak_for_a_picture(("", ""), 0);
        assert_eq!(tell(&mut shell, SpeechEvent::Keys(Pressed::Escape)), []);
    }

    #[test]
    fn the_message_box_shows_that_it_listens_and_makes_no_sound() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        shell.start(&mut Vec::new());
        let mut actions = Vec::new();
        shell.speak_for_a_picture(("", ""), 0);
        assert!(shell.speaking_here());
        shell.speech_event(SpeechEvent::Dictation(DictationEvent::Listening), true, &mut actions);
        shell.speech_event(SpeechEvent::Keys(Pressed::Down), true, &mut actions);
        assert!(actions.iter().any(|action| matches!(action, Action::Speech(Speak::Stop))), "it did end");
        assert_eq!(cues(&mut actions), []);
    }
}
