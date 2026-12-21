//! The settings' Dictation page: the model that listens to the user, the keys that dictate in any program, what is
//! done to the words, and what was said before; and, in the page's place, the models to choose from with how the
//! one in use is run. What happens when the user speaks is `speech.rs`.
//!
//! Nothing here is loaded, downloaded or listened to before the user asks: a page of buttons.

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use std::borrow::Cow;

use atroxabot_core::speech::{self, OwnWord, SpeechModel, Wait, language_name, models_for, tidy};
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
use winit::window::CursorIcon;

use super::group::{Group, PAD, UNDER, Words, at_right, button_width, caption, icon_at, light, note, seen};
use super::menu::Menu;
use super::settings::{Adding, Ends, NAME, Settings, URL};
use super::speech::Engine;
use super::thread::card_ground;
use super::widgets::veiled;
use super::{Shell, ago};
use crate::app::Action;
use crate::elsewhere::{Chord, QUIETS};
use crate::paint::{Painter, Rect, fade, mix};
use crate::speech::Speak;
use crate::theme;
use crate::tip::Tip;
use crate::ui::{ButtonStyle, Ui, button, icon, icon_button, id};

/// How many models stand side by side: those that suit the language best.
const BEST: usize = 3;
/// How long a loaded model may stay, in minutes, and what each is called. 0: while the app runs.
pub(super) const KEPT: [(u32, &str); 5] =
    [(2, "2 minutes"), (10, "10 minutes"), (30, "30 minutes"), (60, "An hour"), (0, "While AtroxaBot runs")];
/// How long what was dictated is kept, in days, and what each is called.
pub(super) const REMEMBERED: [(u32, &str); 4] = [(0, "Not at all"), (1, "A day"), (7, "A week"), (30, "A month")];
/// How many earlier dictations the page lists.
const LISTED: usize = 5;
/// How tall the card of a model is.
const CARD: f32 = 318.0;

/// Which of the user's keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keys {
    /// Those that dictate.
    Dictate,
    /// Those that paste what was said last once more.
    Again,
}

/// What the page keeps while it is open.
#[derive(Default)]
pub(super) struct SpeechPage {
    /// The models to choose from show, in the page's place.
    pub(super) choosing: bool,
    /// All of them, not only those that suit best.
    all: bool,
    /// The keys being chosen, and those that are down so far.
    keys: Option<(Keys, Option<Chord>)>,
    /// Why the keys last pressed cannot be used.
    refused: Option<(Keys, &'static str)>,
    /// Keys pressed in the app's own window, for the next frame to take.
    picked: Option<Picked>,
    /// The keys whose cross was clicked: they are none from the next look at the settings on.
    cleared: Option<Keys>,
    /// The model whose delete button was clicked once.
    armed: Option<&'static str>,
    /// It was looked what is on this computer since the page opened.
    looked: bool,
}

/// What was pressed in the app's own window while keys are chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picked {
    /// These keys.
    Keys(Chord),
    /// Esc: the keys stay as they were.
    Nothing,
}

/// What can be done with a model, as its button says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deed {
    Fetch,
    Pause,
    Use,
    Remove,
    Arm,
    About,
}

/// `bytes` as a person reads a file's size.
fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1_000_000.0;
    if megabytes >= 1000.0 { format!("{:.1} GB", megabytes / 1000.0) } else { format!("{megabytes:.0} MB") }
}

/// How long a download still takes, in words.
fn left(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds} s left"),
        60..=5_999 => format!("{} min left", seconds.div_ceil(60)),
        _ => format!("{} h left", seconds.div_ceil(3600)),
    }
}

/// How long the user waits for their words once they stop speaking a sentence, and where that is known
/// from: this computer, once a model listened on it (measured for that one, worked out for the others);
/// before that, the catalog's laptop without a graphics card to speak of, which is said in a word only.
fn wait(model: &SpeechModel, shell: &Shell) -> (String, String) {
    match shell.speech.paces.wait(model, shell.config.speech.processor) {
        Some(Wait { ms, on: Some(device) }) => (seconds(ms), format!("Measured on this computer, on {device}")),
        Some(Wait { ms, on: None }) => {
            (format!("About {}", seconds(ms)), "Worked out from the models that listened on this computer".to_owned())
        }
        None => {
            let roughly = match model.work {
                _ if model.is_quick() => "Short",
                0..=4_000 => "Medium",
                _ => "Long",
            };
            (roughly.to_owned(), "On a laptop without a graphics card. Measured here once a model listened".to_owned())
        }
    }
}

/// `ms` in seconds, as exactly as a wait is felt: in tenths, and from ten on in whole ones.
fn seconds(ms: u32) -> String {
    let tenths = ((ms + 50) / 100).max(1);
    if tenths < 100 { format!("{}.{} s", tenths / 10, tenths % 10) } else { format!("{} s", (tenths + 5) / 10) }
}

/// How many of a hundred words a model gets wrong of `language`.
fn wrong(model: &SpeechModel, language: &str) -> String {
    model.wrong(language).map_or_else(
        || "Not measured".to_owned(),
        |of_a_thousand| format!("{}.{}%", of_a_thousand / 10, of_a_thousand % 10),
    )
}

/// Which languages a model hears, in a few words.
fn hears(model: &SpeechModel) -> String {
    match model.languages {
        [] => String::new(),
        [(only, _)] => language_name(only).to_owned(),
        many => format!("{} languages", many.len()),
    }
}

/// A model in a line, for somebody who speaks `language`: who made it, how well it hears them, what it hears.
fn standing(model: &SpeechModel, language: &str) -> String {
    if !model.hears(language) {
        let spoken = if language.is_empty() { "several languages" } else { language_name(language) };
        return format!("{} · {} · Not for {spoken}", model.maker, hears(model));
    }
    match model.wrong(language) {
        Some(_) => format!("{} · {} wrong words · {}", model.maker, wrong(model, language), hears(model)),
        None => format!("{} · {}", model.maker, hears(model)),
    }
}

impl Settings {
    /// Shows the models to choose from, in the Dictation page's place.
    pub(super) fn choose_model(&mut self) {
        self.speech.choosing = true;
    }

    /// Whether the user is pressing the keys they choose: every key is theirs to press meanwhile.
    pub(super) fn chooses_keys(&self) -> bool {
        self.speech.keys.is_some()
    }

    /// Goes from the models back to the page they are chosen for. Returns whether they were what showed.
    pub(super) fn back_from_models(&mut self) -> bool {
        self.scroll.reset();
        self.speech.armed = None;
        std::mem::take(&mut self.speech.choosing)
    }

    /// These keys are down while the user chooses theirs.
    pub(super) fn pressing(&mut self, chord: Chord) {
        if let Some((_, down)) = &mut self.speech.keys {
            *down = Some(chord);
        }
    }

    /// The user pressed the keys they choose; none for Esc, which leaves them as they were. Returns whether
    /// the settings changed.
    pub(super) fn chosen(&mut self, chord: Option<Chord>, settings: &mut speech::Speech) -> bool {
        let Some((which, _)) = self.speech.keys.take() else { return false };
        let Some(chord) = chord else { return false };
        if let Some(why) = chord.problem() {
            self.speech.refused = Some((which, why));
            return false;
        }
        self.speech.refused = None;
        let text = chord.text();
        let (mine, other) = match which {
            Keys::Dictate => (&mut settings.shortcut, &mut settings.again),
            Keys::Again => (&mut settings.again, &mut settings.shortcut),
        };
        // The same keys cannot do both.
        if *other == text {
            other.clear();
        }
        let changed = *mine != text;
        *mine = text;
        changed
    }

    /// A key in the app's own window while the user chooses theirs: where the system does not hand the app
    /// every key, this is how they are heard. Returns whether the key was taken.
    pub(super) fn choosing_key(&mut self, event: &KeyEvent, mods: ModifiersState) -> bool {
        if self.speech.keys.is_none() {
            return false;
        }
        if event.state.is_pressed() && !event.repeat {
            if matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
                self.speech.picked = Some(Picked::Nothing);
            } else if let PhysicalKey::Code(code) = event.physical_key
                && let Some(chord) = Chord::pressed(code, mods)
            {
                self.speech.picked = Some(Picked::Keys(chord));
            }
        }
        true
    }

    /// The Dictation page, or the models to choose from in its place. Returns where it ends.
    pub(super) fn dictation(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        if !std::mem::replace(&mut self.speech.looked, true) {
            shell.speech.looked = true;
            actions.push(Action::Speech(Speak::Look));
        }
        let picked = self.speech.picked.take().map(|picked| match picked {
            Picked::Keys(chord) => Some(chord),
            Picked::Nothing => None,
        });
        if let Some(picked) = picked
            && self.chosen(picked, &mut shell.config.speech)
        {
            actions.push(Action::SaveConfig);
        }
        if self.speech.choosing {
            return self.models(p, ui, (x, y, w), shell, actions);
        }
        let before = shell.config.speech.clone();
        let Some(model) = SpeechModel::by_id(&before.model).filter(|model| shell.speech.installed.contains(&model.id))
        else {
            // Nothing else is there to set until something listens.
            let mut group = Group::open(p, "listener", (x, y, w));
            let words = ("Speak instead of typing", "Here and in any other program, with a model on this computer.");
            if group.button(p, ui, words, ("Choose a model", ButtonStyle::Primary)) {
                self.speech.choosing = true;
                self.scroll.reset();
            }
            return group.close(p, ui);
        };
        let mut settings = before.clone();

        let mut group = Group::open(p, "listener", (x, y, w));
        let standing = match &shell.speech.engine {
            Engine::Loading => "Getting ready".to_owned(),
            Engine::Ready { device, .. } => format!("Ready, on {device}"),
            Engine::Failed(why) => why.clone(),
            Engine::Asleep => "Loads when you speak".to_owned(),
        };
        if group.leads(p, ui, ("Speech model", &standing), model.name, None) {
            self.speech.choosing = true;
            self.scroll.reset();
        }
        group.choice(p, ui, shell, ("You speak", ""), (language_name(&settings.language), Menu::SpeechLanguage));
        let microphone = shell.config.voice.input_device.clone();
        let label = if microphone.is_empty() { "The system's" } else { microphone.as_str() };
        group.choice(p, ui, shell, ("Microphone", ""), (label, Menu::Microphone));
        let y = group.close(p, ui) + UNDER;

        let y = self.keys(p, ui, (x, y, w), shell, &mut settings) + UNDER;
        let y = Self::while_speaking(p, ui, (x, y, w), shell, &mut settings) + UNDER;
        let y = Self::written(p, ui, (x, y, w), shell, &mut settings, actions) + UNDER;
        let y = self.own_words(p, ui, (x, y, w), &mut settings) + UNDER;
        if settings != before {
            shell.config.speech = settings;
            actions.push(Action::SaveConfig);
        }
        Self::said_before(p, ui, (x, y, w), shell, actions)
    }

    /// The keys that work in any program. Returns where they end.
    fn keys(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &Shell,
        settings: &mut speech::Speech,
    ) -> f32 {
        let (y, _) = caption(p, ui, (x, y, w), "Keys, in any program", None);
        let mut group = Group::open(p, "keys", (x, y, w));
        let hold = ("Dictate", "Hold them while you speak. Your words appear where you type.");
        self.keys_row(p, ui, &mut group, Keys::Dictate, hold, &settings.shortcut);
        let tapped = ("Tap to keep listening", "A short press listens until you press again.");
        if group.switch(p, ui, tapped, settings.hands_free) {
            settings.hands_free = !settings.hands_free;
        }
        self.keys_row(p, ui, &mut group, Keys::Again, ("Paste the last one again", ""), &settings.again);
        match self.speech.cleared.take() {
            Some(Keys::Dictate) => settings.shortcut.clear(),
            Some(Keys::Again) => settings.again.clear(),
            None => {}
        }
        let mut y = group.close(p, ui);
        if let Some(trouble) = &shell.speech.trouble {
            y = note(p, (x, y + 12.0, w), trouble);
        }
        y
    }

    /// What is heard and seen while the user speaks. Returns where it ends.
    fn while_speaking(
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        settings: &mut speech::Speech,
    ) -> f32 {
        let (y, _) = caption(p, ui, (x, y, w), "While you speak", None);
        let mut group = Group::open(p, "speaking", (x, y, w));
        if group.switch(p, ui, ("Play sounds", "A soft click when it starts and stops listening."), settings.sounds) {
            settings.sounds = !settings.sounds;
        }
        if QUIETS {
            let others = ("Music and videos", "They come back after.");
            group.choice(p, ui, shell, others, (settings.quiet.label(), Menu::SpeechQuiet));
        }
        let shown = ("Bar at the bottom of the screen", "It shows what you say. Off, it is at the top.");
        if group.switch(p, ui, shown, settings.below) {
            settings.below = !settings.below;
        }
        group.close(p, ui)
    }

    /// What becomes of the words. Returns where it ends.
    fn written(
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        settings: &mut speech::Speech,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let (y, _) = caption(p, ui, (x, y, w), "The text", None);
        let mut group = Group::open(p, "written", (x, y, w));
        let typed = ("Type it where I am", "Off, it is only copied, for you to paste.");
        if group.switch(p, ui, typed, settings.paste) {
            settings.paste = !settings.paste;
        }
        if settings.paste {
            // A space before the words needs no asking for where the program says what stands there.
            let spaced = if crate::elsewhere::ASKS {
                "Only where a program does not say what stands before the cursor."
            } else {
                "So that what you say next follows on."
            };
            if group.switch(p, ui, ("Add a space after it", spaced), settings.space) {
                settings.space = !settings.space;
            }
        }
        let slips = ("Leave out slips", "No \u{201c}uh\u{201d} and \u{201c}um\u{201d}, and no word said twice.");
        if group.switch(p, ui, slips, settings.fillers) {
            settings.fillers = !settings.fillers;
        }
        // In the words of the language that is spoken; the English ones are understood beside them.
        let (line, paragraph) = speech::break_words(&settings.language);
        let breaks = if (line, paragraph) == speech::break_words("en") {
            format!("Say \u{201c}{line}\u{201d}, or \u{201c}{paragraph}\u{201d} for an empty line between.")
        } else {
            format!("Say \u{201c}{line}\u{201d} or \u{201c}{paragraph}\u{201d}. The English words work too.")
        };
        if group.switch(p, ui, ("Break the line when I say so", &breaks), settings.breaks) {
            settings.breaks = !settings.breaks;
        }
        let tidier = shell.config.connection(&settings.tidy).filter(tidy::can_tidy);
        let sent = if tidier.is_some() {
            "Fixes punctuation and what you corrected. Your words are sent to it."
        } else {
            "A provider can fix punctuation. Off, nothing leaves this computer."
        };
        let label = tidier.as_ref().map_or("Nobody", |connection| connection.name.as_str());
        group.choice(p, ui, shell, ("Have it tidied by", sent), (label, Menu::TidyProvider));
        if let Some(connection) = &tidier {
            let label = shell.tidy_model_label(connection);
            let quick = ("With the model", "A quick one keeps you waiting least.");
            if group.choice(p, ui, shell, quick, (&label, Menu::TidyModel)) {
                shell.want_models(connection, actions);
            }
        }
        group.close(p, ui)
    }

    /// A row of `group` with the keys `which` at its right: a click on them has the user press others.
    fn keys_row(&mut self, p: &mut Painter, ui: &mut Ui, group: &mut Group, which: Keys, words: Words, keys: &str) {
        const CAP: f32 = 26.0;
        let t = p.theme;
        let choosing = self.speech.keys.filter(|(of, _)| *of == which);
        let refused = self.speech.refused.filter(|(of, _)| *of == which).map(|(_, why)| why);
        // Why the keys last pressed cannot be used stands where the row says what they are for.
        let row = group.row(p, (words.0, refused.unwrap_or(words.1)), 250.0);
        let clearing = choosing.is_none() && !keys.is_empty();
        let names: Vec<&str> = match choosing {
            Some((_, down)) => down.map(Chord::names).unwrap_or_default(),
            None => keys.split('+').filter(|name| !name.is_empty()).collect(),
        };
        let says = if choosing.is_some() { "Press the keys" } else { "Choose keys" };
        let names = if names.is_empty() { vec![says] } else { names };
        let labels: Vec<_> = names.into_iter().map(|name| p.layout(name, theme::ROW_NOTE, None)).collect();
        let width = labels.iter().map(|label| label.width() + 16.0).sum::<f32>() + 5.0 * (labels.len() as f32 - 1.0);
        let end = row.right() - PAD - if clearing { 30.0 } else { 0.0 };
        let field = Rect::new(end - width - 5.0, row.y + (row.h - 36.0) * 0.5, width + 10.0, 36.0);
        let hovered = ui.hovered(field);
        let lit = ui.anim(id(("keys", words.0)), f32::from(u8::from(hovered || choosing.is_some())));
        p.rect(field, fade(t.text, 0.07 * lit), theme::RADIUS_SM);
        let mut at = end - width;
        for label in &labels {
            // Each key as a key.
            let cap = Rect::new(at, field.y + 5.0, label.width() + 16.0, CAP);
            p.rect(cap, fade(t.text, 0.09), 6.0);
            p.text(label, cap.x + 8.0, cap.y + (CAP - label.height()) * 0.5, t.text);
            at = cap.right() + 5.0;
        }
        if clearing && icon_at(p, ui, row, icon::X).1 {
            self.speech.cleared = Some(which);
            self.speech.refused = None;
        } else if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(field) && choosing.is_none() {
                (self.speech.keys, self.speech.refused) = (Some((which, None)), None);
            }
        }
        // A click anywhere else leaves the keys as they were.
        if choosing.is_some() && ui.pressed && !hovered {
            self.speech.keys = None;
        }
    }

    /// The names, words and signs of the user's own: what the model is told to expect, what is written in
    /// the place of what it hears instead, and what is left out. Returns where they end.
    fn own_words(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        settings: &mut speech::Speech,
    ) -> f32 {
        let (y, _) = caption(p, ui, (x, y, w), "Your names and words", None);
        let mut group = Group::open(p, "words", (x, y, w));
        let mut remove = None;
        for (index, own) in settings.words.iter().enumerate() {
            let heard = own.heard.join(", ");
            // What it is called by, and what is done with it.
            let (name, does) = if own.leaves_out() {
                (heard.as_str(), "Left out".to_owned())
            } else if heard.is_empty() {
                (own.word.as_str(), "Spelled this way".to_owned())
            } else if own.is_word() {
                (own.word.as_str(), format!("Also written for: {heard}"))
            } else {
                (own.word.as_str(), format!("Written for: {heard}"))
            };
            let row = group.row(p, (name, &does), 40.0);
            if icon_at(p, ui, row, icon::TRASH).1 {
                remove = Some(index);
            }
        }
        if let Some(index) = remove {
            settings.words.remove(index);
        }
        if self.adding == Adding::Word {
            self.add_word(p, ui, &mut group, settings);
        } else {
            if settings.words.is_empty() {
                group.quiet(p, "Names it gets wrong, words of your trade, and what to leave out.");
            }
            if group.add(p, ui, "Add a word", PAD) {
                self.add(Adding::Word);
            }
        }
        group.close(p, ui)
    }

    /// The form a word is added with, on the sheet `group`.
    fn add_word(&mut self, p: &mut Painter, ui: &mut Ui, group: &mut Group, settings: &mut speech::Speech) {
        let form = self.form(p, group, 180.0, PAD);
        let field = |at: f32| Rect::new(form.x + PAD, form.y + at, form.w - 2.0 * PAD, 42.0);
        self.field(p, ui, NAME, field(PAD), "A name, word or sign as it is written, or nothing to leave words out");
        let word = self.fields.text(NAME).split_whitespace().collect::<Vec<_>>().join(" ");
        // A name is heard as itself too; a sign, and what is left out, only as what is said here.
        let instead = if word.chars().any(char::is_alphanumeric) {
            "What is written instead by mistake, with commas (optional)"
        } else {
            "What is written instead, with commas"
        };
        self.field(p, ui, URL, field(PAD + 52.0), instead);
        let heard: Vec<String> = (self.fields.text(URL).split(','))
            .map(|heard| heard.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|heard| !heard.is_empty())
            .collect();
        let own = OwnWord { word, heard };
        let yes = if own.leaves_out() && own.does() { "Leave out" } else { "Add" };
        match self.ends(p, ui, form, yes, own.does()) {
            Some(Ends::Done) => {
                // One of each: a word by how it is written, what is left out by all of it.
                settings.words.retain(|known| {
                    if own.leaves_out() { *known != own } else { !known.word.eq_ignore_ascii_case(&own.word) }
                });
                settings.words.push(own);
                self.add(Adding::Nothing);
            }
            Some(Ends::Left) => self.add(Adding::Nothing),
            None => {}
        }
    }

    /// The last things that were dictated, each to copy again, how long they are kept, and what forgets them
    /// all. Returns where they end.
    fn said_before(
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let some = !shell.speech.said.0.is_empty();
        let (y, forget) = caption(p, ui, (x, y, w), "What you dictated", some.then_some(("Forget all", true)));
        if forget {
            shell.speech.said.0.clear();
            actions.push(Action::Speech(Speak::ForgetKept));
        }
        let mut group = Group::open(p, "said", (x, y, w));
        let days = shell.config.speech.history;
        let label = REMEMBERED.iter().find(|(kept, _)| *kept == days).map_or("A week", |(_, label)| label);
        let kept = ("Remember it for", "In a file on this computer, to copy it again.");
        group.choice(p, ui, shell, kept, (label, Menu::SpeechHistory));
        let now = atroxabot_core::unix_now();
        let hides = shell.config.streamer;
        for said in shell.speech.said.0.iter().take(LISTED) {
            let row = group.space(p, 42.0, PAD);
            if !seen(p, row) {
                continue;
            }
            let hovered = ui.hovered(row);
            let lit = ui.anim(id(("said", said.at)), f32::from(u8::from(hovered)));
            light(p, p.here(), row, lit);
            let when = p.layout(&ago(now, said.at), theme::ROW_NOTE, None);
            // On one line: a line break that was said is a space here.
            let line = if said.text.contains('\n') {
                Cow::Owned(said.text.split_whitespace().collect::<Vec<_>>().join(" "))
            } else {
                Cow::Borrowed(said.text.as_str())
            };
            let mut words = p.layout(&line, theme::ROW_NOTE, None);
            words.truncate(p.fonts, row.w - 2.0 * PAD - 44.0 - when.width());
            let at = (row.x + PAD, row.y + (row.h - words.height()) * 0.5);
            let ink = mix(t.text_muted, t.text, lit);
            // What was said is nobody else's to read: in streamer mode it shows under the mouse only.
            if hides && !hovered {
                veiled(p, &words, at, ink);
            } else {
                p.text(&words, at.0, at.1, ink);
            }
            let end = row.right() - PAD;
            p.text(&when, end - 26.0 - when.width(), row.y + (row.h - when.height()) * 0.5, t.text_faint);
            icon::draw(p, icon::COPY, (end - 7.0, row.y + row.h * 0.5), 14.0, mix(t.text_faint, t.text, lit));
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    actions.push(Action::Copy(said.text.clone()));
                }
            }
        }
        group.close(p, ui)
    }

    /// The models to choose from, in the page's place: those that suit the language best side by side, the
    /// others in lists, and how the one in use is run. Returns where it ends.
    fn models(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let language = shell.config.speech.language.clone();
        let mut group = Group::open(p, "spoken", (x, y, w));
        let spoken = ("You speak", "What understands it best comes first. Every model runs on this computer.");
        group.choice(p, ui, shell, spoken, (language_name(&language), Menu::SpeechLanguage));
        let mut y = group.close(p, ui) + 16.0;

        let all = models_for(&language);
        let mut deed = None;
        let (gap, best) = (12.0, all.len().min(BEST));
        let wide = ((w - gap * (BEST as f32 - 1.0)) / BEST as f32).floor();
        for (slot, model) in all.iter().take(best).enumerate() {
            let card = Rect::new(x + slot as f32 * (wide + gap), y, wide, CARD);
            deed = self.model_card(p, ui, card, model, shell, slot == 0).map(|done| (*model, done)).or(deed);
        }
        y = if best > 0 { y + CARD } else { note(p, (x, y, w), "No model for this language yet.") } + UNDER;

        // What is on this computer or on its way is never behind a click, whichever language it is for.
        let held = |model: &&'static SpeechModel| {
            let view = &shell.speech;
            view.installed.contains(&model.id)
                || view.fetching.contains_key(model.id)
                || view.begun.contains_key(model.id)
        };
        let shown = |model: &SpeechModel| all.iter().take(best).any(|best| best.id == model.id);
        let mine: Vec<_> = speech::SPEECH_MODELS.iter().filter(|model| !shown(model)).filter(held).collect();
        if !mine.is_empty() {
            let (top, _) = caption(p, ui, (x, y, w), "On this computer", None);
            let mut group = Group::open(p, "models-held", (x, top, w));
            for &model in &mine {
                deed = self.model_row(p, ui, &mut group, model, shell).map(|done| (model, done)).or(deed);
            }
            y = group.close(p, ui) + UNDER;
        }

        // The others, when asked for.
        let others: Vec<_> =
            all.iter().skip(best).filter(|model| !mine.iter().any(|mine| mine.id == model.id)).copied().collect();
        if !others.is_empty() {
            let label = if self.speech.all { "Show fewer".to_owned() } else { format!("Show {}", others.len()) };
            let (top, clicked) = caption(p, ui, (x, y, w), "More models", Some((&label, true)));
            let mut group = Group::open(p, "models-more", (x, top, w));
            if self.speech.all {
                for model in others {
                    deed = self.model_row(p, ui, &mut group, model, shell).map(|done| (model, done)).or(deed);
                }
            }
            y = group.close(p, ui) + if self.speech.all { UNDER } else { 12.0 };
            if clicked {
                self.speech.all = !self.speech.all;
            }
        }
        // A click takes back a delete that was only armed: on it, it is done, and on a bin that one is armed. It
        // waits for the release, by which the button that was pressed is still to be there.
        if ui.released {
            self.speech.armed = None;
        }
        match deed {
            Some((model, Deed::Fetch)) => shell.fetch_model(model, actions),
            Some((model, Deed::Pause)) => actions.push(Action::Speech(Speak::Pause(model))),
            Some((model, Deed::Use)) => shell.use_model(model.id, actions),
            Some((model, Deed::Arm)) => self.speech.armed = Some(model.id),
            Some((model, Deed::Remove)) => shell.remove_model(model, actions),
            Some((model, Deed::About)) => actions.push(Action::OpenLink(model.page())),
            None => {}
        }
        Self::how_it_runs(p, ui, (x, y, w), shell, actions)
    }

    /// How the model in use is run, and where the models are. Returns where it ends.
    fn how_it_runs(
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let (y, _) = caption(p, ui, (x, y, w), "How it runs", None);
        let mut group = Group::open(p, "runs", (x, y, w));
        let minutes = shell.config.speech.keep;
        let label = KEPT.iter().find(|(kept, _)| *kept == minutes).map_or("10 minutes", |(_, label)| label);
        let kept = ("Keep it loaded for", "Loaded, the first word needs no wait. It takes memory meanwhile.");
        group.choice(p, ui, shell, kept, (label, Menu::SpeechKeep));
        let processor = ("Use the processor only", "Slower. For when the graphics card gives trouble or is busy.");
        if group.switch(p, ui, processor, shell.config.speech.processor) {
            shell.config.speech.processor = !shell.config.speech.processor;
            actions.push(Action::SaveConfig);
        }
        let folder = shell.config.speech.models_folder();
        let shown = folder.as_ref().map(|folder| folder.display().to_string()).unwrap_or_default();
        let moving = shell.speech.moving;
        let (change, open) = (button_width(p, "Move"), button_width(p, "Open"));
        let title = if moving { "Moving the models" } else { "Models are kept in" };
        let row = group.row(p, (title, &shown), change + open + 24.0);
        if button(p, ui, at_right(row, change, 0.0), "Move", ButtonStyle::Soft, !moving) {
            actions.push(Action::Speech(Speak::PickFolder));
        }
        if button(p, ui, at_right(row, open, change + 8.0), "Open", ButtonStyle::Soft, true)
            && let Ok(folder) = folder
        {
            // It may not be there before the first download.
            let _ = std::fs::create_dir_all(&folder);
            actions.push(Action::OpenFile(folder));
        }
        group.close(p, ui)
    }

    /// One of the models that suit best, as a card: who made it, what it is like, its figures side by side
    /// with the others', and what can be done with it. `first` is the one that suits best of all.
    fn model_card(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        card: Rect,
        model: &'static SpeechModel,
        shell: &Shell,
        first: bool,
    ) -> Option<Deed> {
        let t = p.theme;
        let mut deed = None;
        p.rect(card, card_ground(&t), theme::CANVAS_RADIUS);
        let (left, inner) = (card.x + PAD, card.w - 2.0 * PAD);
        let mut name = p.layout(model.name, theme::CARD, None);
        name.truncate(p.fonts, inner);
        p.text(&name, left, card.y + 14.0, t.text);
        // Who made it, which is the way to its page.
        let maker = p.layout(model.maker, theme::TINY, None);
        let about = Rect::new(left - 6.0, card.y + 35.0, maker.width() + 31.0, 22.0);
        let hovered = ui.hovered(about);
        let lit = ui.anim(id(("model-page", model.id)), f32::from(u8::from(hovered)));
        let ink = mix(t.text_muted, t.text, lit);
        p.rect(about, fade(t.text, 0.07 * lit), theme::RADIUS_SM);
        p.text(&maker, left, card.y + 39.0, ink);
        icon::draw(p, icon::ARROW_OUT, (left + maker.width() + 11.0, card.y + 46.5), 11.0, ink);
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(about) {
                deed = Some(Deed::About);
            }
        }
        ui.tip(id(("about-model", model.id)), about, || Tip::text(format!("About {} · {}", model.name, model.licence)));
        let says = p.layout(model.note, theme::TINY, Some(inner));
        let clip = p.push_clip(Rect::new(left, card.y + 62.0, inner, 54.0).intersect(p.clip()));
        p.text(&says, left, card.y + 62.0, t.text_muted);
        p.set_clip(clip);
        let languages = match model.languages {
            [(only, _)] => language_name(only).to_owned(),
            many => many.len().to_string(),
        };
        let (waits, measured) = wait(model, shell);
        let facts = [
            ("Wait when you stop", waits),
            ("Wrong words", wrong(model, &shell.config.speech.language)),
            ("Languages", languages),
            ("Your own words", if model.words { "While listening" } else { "Afterwards" }.to_owned()),
        ];
        let top = card.y + 128.0;
        let mut fy = top;
        for (what, value) in facts {
            p.rect(Rect::new(left, fy, inner, 1.0), t.border, 0.0);
            p.label(what, theme::TINY, left, fy + 8.0, t.text_muted);
            let value = p.layout(&value, theme::TINY, None);
            p.text(&value, left + inner - value.width(), fy + 8.0, t.text);
            fy += 33.0;
        }
        // Whose wait that is: this computer's, or the catalog's laptop's.
        ui.tip(id(("model-wait", model.id)), Rect::new(left, top, inner, 33.0), || Tip::text(measured));
        // Both ways the names and words of the Dictation page are written the user's way: what differs is when.
        ui.tip(id(("own-words", model.id)), Rect::new(left, fy - 33.0, inner, 33.0), || {
            Tip::text(if model.words {
                "It is told your names and words before it listens"
            } else {
                "Your names and words are put right once the text is written"
            })
        });
        let foot = Rect::new(left, card.bottom() - 50.0, inner, 34.0);
        self.model_action(p, ui, foot, model, shell, first).or(deed)
    }

    /// A model as a row of the list `group`: what it is, the way to its page, and what can be done with it.
    fn model_row(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        group: &mut Group,
        model: &'static SpeechModel,
        shell: &Shell,
    ) -> Option<Deed> {
        let row = group.row(p, (model.name, &standing(model, &shell.config.speech.language)), 230.0);
        if !seen(p, row) {
            return None;
        }
        let about = Rect::new(row.right() - PAD - 214.0, row.y + (row.h - 28.0) * 0.5, 28.0, 28.0);
        let asked = icon_button(p, ui, about, icon::ARROW_OUT, true);
        ui.tip(id(("about-model", model.id)), about, || Tip::text(format!("{} {}", model.note, model.licence)));
        let foot = Rect::new(row.right() - PAD - 178.0, row.y + (row.h - 34.0) * 0.5, 178.0, 34.0);
        let done = self.model_action(p, ui, foot, model, shell, false);
        if asked { Some(Deed::About) } else { done }
    }

    /// What can be done with `model`, in `rect`: download it, wait for it, use it, delete it. `first` is the
    /// one that suits best, whose download is the thing to do.
    fn model_action(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        rect: Rect,
        model: &'static SpeechModel,
        shell: &Shell,
        first: bool,
    ) -> Option<Deed> {
        let t = p.theme;
        let view = &shell.speech;
        let mid = rect.y + rect.h * 0.5;
        if let Some(fetching) = view.fetching.get(model.id) {
            // How far it is, with what stops it.
            let part = (fetching.done as f64 / model.size.max(1) as f64).clamp(0.0, 1.0) as f32;
            let bar = Rect::new(rect.x, rect.bottom() - 6.0, rect.w - 38.0, 4.0);
            p.rect(bar, t.border_strong, 2.0);
            p.rect(Rect::new(bar.x, bar.y, (bar.w * part).max(4.0), bar.h), t.text, 2.0);
            let percent = format!("{:.0}%", part * 100.0);
            p.label(&percent, theme::TINY, rect.x, rect.y + 4.0, t.text);
            if let Some(seconds) = fetching.left(model.size) {
                let left = p.layout(&left(seconds), theme::TINY, None);
                p.text(&left, bar.right() - left.width(), rect.y + 4.0, t.text_faint);
            }
            let pause = Rect::new(rect.right() - 30.0, rect.y + 2.0, 30.0, 30.0);
            let paused = icon_button(p, ui, pause, icon::PAUSE, true);
            ui.tip(id(("pause", model.id)), pause, || Tip::text("Pause: what is there stays"));
            return paused.then_some(Deed::Pause);
        }
        let installed = view.installed.contains(&model.id);
        if installed {
            let bin = Rect::new(rect.right() - 30.0, rect.y + 2.0, 30.0, 30.0);
            let main = Rect::new(rect.x, rect.y, rect.w - 38.0, rect.h);
            if self.speech.armed == Some(model.id) {
                let sure = button(p, ui, rect, "Delete it", ButtonStyle::Danger, true);
                return sure.then_some(Deed::Remove);
            }
            let binned = icon_button(p, ui, bin, icon::TRASH, true);
            ui.tip(id(("bin", model.id)), bin, || Tip::text(format!("Delete it: frees {}", size(model.size))));
            if binned {
                return Some(Deed::Arm);
            }
            if shell.config.speech.model == model.id {
                let words = p.layout("In use", theme::LABEL, None);
                let at = main.x + (main.w - words.width() - 22.0) * 0.5;
                icon::draw(p, icon::CHECK, (at + 7.0, mid), 14.0, t.text);
                p.text(&words, at + 22.0, mid - words.height() * 0.5, t.text);
                return None;
            }
            return button(p, ui, main, "Use", ButtonStyle::Soft, true).then_some(Deed::Use);
        }
        if let Some(why) = view.failed.get(model.id) {
            let clicked = button(p, ui, rect, "Try again", ButtonStyle::Soft, true);
            ui.tip(id(("failed", model.id)), rect, || Tip::text(why.clone()));
            return clicked.then_some(Deed::Fetch);
        }
        let label = match view.begun.get(model.id) {
            Some(done) => {
                let part = (*done as f64 / model.size.max(1) as f64 * 100.0).clamp(0.0, 99.0);
                format!("Go on · {part:.0}%")
            }
            None => format!("Download · {}", size(model.size)),
        };
        let style = if first && view.installed.is_empty() { ButtonStyle::Primary } else { ButtonStyle::Soft };
        button(p, ui, rect, &label, style, true).then_some(Deed::Fetch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_is_said_in_tenths_and_long_ones_in_whole_seconds() {
        assert_eq!(seconds(0), "0.1 s");
        assert_eq!(seconds(143), "0.1 s");
        assert_eq!(seconds(160), "0.2 s");
        assert_eq!(seconds(1_970), "2.0 s");
        assert_eq!(seconds(9_940), "9.9 s");
        assert_eq!(seconds(9_960), "10 s");
        assert_eq!(seconds(15_600), "16 s");
    }

    #[test]
    fn sizes_and_times_read_as_a_person_says_them() {
        assert_eq!(size(1_241_056), "1 MB");
        assert_eq!(size(640_000_000), "640 MB");
        assert_eq!(size(2_500_000_000), "2.5 GB");
        assert_eq!(left(42), "42 s left");
        assert_eq!(left(61), "2 min left");
        assert_eq!(left(7_300), "3 h left");
    }

    #[test]
    fn keys_are_taken_only_when_they_can_be_and_never_do_two_things() {
        let mut settings = Settings::new(super::super::settings::Tab::Dictation);
        let (keys, none) = ("Ctrl+Space".to_owned(), String::new());
        let mut speech = speech::Speech { shortcut: none, again: keys, ..speech::Speech::default() };
        // Nothing is being chosen: nothing changes.
        assert!(!settings.chosen(Chord::parse("Ctrl+Space"), &mut speech));
        settings.speech.keys = Some((Keys::Dictate, None));
        assert!(settings.chosen(Chord::parse("Ctrl+Space"), &mut speech));
        assert_eq!((speech.shortcut.as_str(), speech.again.as_str()), ("Ctrl+Space", ""));
        // Keys that every program needs are refused, with why; Esc leaves them be.
        settings.speech.keys = Some((Keys::Again, None));
        let main = if cfg!(target_os = "macos") { "Cmd+Space" } else { "Ctrl+Space" };
        let copy = Chord { key: Some(winit::keyboard::KeyCode::KeyC), ..Chord::parse(main).expect("keys") };
        assert!(!settings.chosen(Some(copy), &mut speech));
        assert!(settings.speech.refused.is_some() && speech.again.is_empty());
        settings.speech.keys = Some((Keys::Again, None));
        assert!(!settings.chosen(None, &mut speech));
        assert!(!settings.chooses_keys());
    }

    #[test]
    fn an_armed_delete_is_done_by_a_click_on_it_and_taken_back_by_one_elsewhere() {
        use atroxabot_core::{Agent, Config};
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let model = models_for(&shell.config.speech.language)[0];
        shell.speech.find(vec![model.id], Vec::new());
        let mut settings = Settings::new(super::super::settings::Tab::Dictation);
        settings.choose_model();
        settings.speech.looked = true;
        let fonts = crate::text::Fonts::load();
        let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
        let view = Rect::new(0.0, 0.0, 900.0, 900.0);
        let mut ui = Ui::default();
        // Pressed in one frame and let go in the next, as a hand does it.
        let mut click = |shell: &mut Shell, settings: &mut Settings, at: (f32, f32)| {
            settings.speech.armed = Some(model.id);
            let mut actions = Vec::new();
            for (pressed, released) in [(true, false), (false, true)] {
                let mut instances = Vec::new();
                let palette = theme::Scheme::Black.palette();
                let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
                ui.begin(0.016, 1.0);
                (ui.mouse, ui.press_pos, ui.pressed, ui.down, ui.released) = (at, at, pressed, pressed, released);
                settings.dictation(&mut p, &mut ui, (0.0, 0.0, 900.0), shell, &mut actions);
                ui.end();
            }
            actions
        };
        // The button is at the foot of the first card, wherever that is.
        let removes =
            |actions: &[Action]| matches!(actions, [Action::Speech(Speak::Remove(gone)), ..] if gone.id == model.id);
        let down = (0..60_u8).map(|step| 8.0 * f32::from(step));
        let done = down.filter(|y| removes(&click(&mut shell, &mut settings, (100.0, *y)))).count();
        assert!(done > 0, "a click on it deletes the model");
        click(&mut shell, &mut settings, (890.0, 890.0));
        assert_eq!(settings.speech.armed, None, "one beside it takes it back");
    }

    #[test]
    fn the_wait_is_this_computers_once_a_model_listened_on_it() {
        use crate::speech::SpeechEvent;
        use atroxabot_core::{Agent, Config};
        use atroxabot_voice::DictationEvent;
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let model = |id: &str| SpeechModel::by_id(id).expect("offered");
        // Before any did, a word for the catalog's laptop, and whose that is.
        let (waits, whose) = wait(model("parakeet-unified-en"), &shell);
        assert_eq!(waits, "Short");
        assert!(whose.starts_with("On a laptop"));
        assert_eq!(wait(model("whisper-large-v3-turbo"), &shell).0, "Long");

        // The engine says how quick it is here when it has loaded the model, and again after what was said.
        let mut actions = Vec::new();
        let kept = |actions: &[Action]| {
            actions.iter().filter(|action| matches!(action, Action::Speech(Speak::Pace(_)))).count()
        };
        "parakeet-unified-en".clone_into(&mut shell.config.speech.model);
        shell.speech_event(SpeechEvent::Dictation(DictationEvent::Pace(104)), false, &mut actions);
        assert_eq!(kept(&actions), 0, "of a model that is not loaded nothing is known");
        let ready = DictationEvent::Ready { device: "RTX 4060".into(), graphics: true, pace: 56 };
        shell.speech_event(SpeechEvent::Dictation(ready.clone()), false, &mut actions);
        assert_eq!(kept(&actions), 1);
        assert_eq!(wait(model("whisper-large-v3-turbo"), &shell).0, "About 1.1 s", "going by silence");
        shell.speech_event(SpeechEvent::Dictation(DictationEvent::Pace(104)), false, &mut actions);
        assert_eq!(kept(&actions), 2);
        let (waits, whose) = wait(model("parakeet-unified-en"), &shell);
        assert_eq!((waits.as_str(), whose.as_str()), ("0.1 s", "Measured on this computer, on RTX 4060"));
        let (waits, whose) = wait(model("whisper-large-v3-turbo"), &shell);
        assert_eq!(waits, "About 2.0 s", "going by speech, which takes longer");
        assert!(whose.starts_with("Worked out"));
        // Loaded again, the silence it hears then changes nothing, and nothing is written.
        shell.speech_event(SpeechEvent::Dictation(ready), false, &mut actions);
        assert_eq!((kept(&actions), wait(model("whisper-large-v3-turbo"), &shell).0.as_str()), (2, "About 2.0 s"));

        // Told to hear with the processor, the graphics card's figure is not this computer's any more.
        shell.config.speech.processor = true;
        assert_eq!(wait(model("parakeet-unified-en"), &shell).0, "Short");
    }

    #[test]
    fn every_model_says_something_of_itself() {
        let shell = Shell::new(atroxabot_core::Config::default(), Vec::new(), Vec::new());
        for model in speech::SPEECH_MODELS {
            assert!(!hears(model).is_empty(), "{}", model.id);
            assert!(!wait(model, &shell).0.is_empty());
            assert!(wrong(model, "en").ends_with('%') || wrong(model, "en") == "Not measured");
            assert!(!standing(model, "en").contains("Not measured"), "{}", model.id);
        }
        // One that does not hear the user says so, and one never measured does not make a figure up.
        let english = SpeechModel::by_id("parakeet-unified-en").expect("a model");
        assert_eq!(standing(english, "en"), "NVIDIA · 4.0% wrong words · English");
        assert_eq!(standing(english, "nl"), "NVIDIA · English · Not for Dutch");
        assert_eq!(standing(english, ""), "NVIDIA · English · Not for several languages");
    }
}
