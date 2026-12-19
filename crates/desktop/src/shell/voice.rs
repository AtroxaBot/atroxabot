//! The settings' Voice page: the model that hears the user, the keys that dictate in other programs, what is
//! done to the words, and where the models are kept; and, in the page's place, the models to choose from.
//! What happens when the user speaks is `speech.rs`.
//!
//! Nothing here is loaded, downloaded or listened to before the user asks: a page of buttons.

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use std::borrow::Cow;

use atroxabot_core::speech::{self, OwnWord, SpeechModel, Wait, language_name, models_for, tidy};
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
use winit::window::CursorIcon;

use super::menu::Menu;
use super::settings::{Adding, Settings};
use super::speech::Engine;
use super::widgets::{dropdown, row, toggle, veiled};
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
    choosing: bool,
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
    /// Shows the models to choose from, in the Voice page's place.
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

    /// The Voice page. Returns where it ends.
    pub(super) fn voice(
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
        // A click elsewhere ends choosing keys, and takes back a delete that was only armed.
        if ui.pressed {
            self.speech.armed = None;
        }
        if self.speech.choosing {
            return self.models(p, ui, (x, y, w), shell, actions);
        }
        let t = p.theme;
        let about = "Speak instead of typing: in the message box, and in any other program. What you say is heard \
                     on this computer.";
        let mut y = Self::title(p, (x, y, w), "Voice", about);
        // A row with a switch at its right. Returns whether the switch was flipped.
        let switch = |p: &mut Painter, ui: &mut Ui, y: f32, (glyph, title, detail): (char, &str, &str), on: bool| {
            let rect = Rect::new(x, y, w, 58.0);
            row(p, rect, (glyph, None), title, detail, 70.0);
            toggle(p, ui, (rect.right() - 52.0, rect.y + 18.0), on, title)
        };
        let before = shell.config.speech.clone();
        let mut settings = before.clone();

        p.label("Speech to text", theme::LABEL, x, y, t.text);
        y += 30.0;
        let in_use = SpeechModel::by_id(&settings.model).filter(|model| shell.speech.installed.contains(&model.id));
        let rect = Rect::new(x, y, w, 58.0);
        let (name, standing) = match (in_use, &shell.speech.engine) {
            (None, _) => ("No model yet".to_owned(), "Choose one to download. Nothing is loaded before you do.".into()),
            (Some(model), Engine::Loading) => (model.name.to_owned(), "Getting ready".to_owned()),
            (Some(model), Engine::Ready { device, .. }) => (model.name.to_owned(), format!("Ready, on {device}")),
            (Some(model), Engine::Failed(why)) => (model.name.to_owned(), why.clone()),
            (Some(model), Engine::Asleep) => {
                (model.name.to_owned(), format!("By {}. Loads when you speak.", model.maker))
            }
        };
        row(p, rect, (icon::MIC, None), &name, &standing, 130.0);
        let (label, style) =
            if in_use.is_some() { ("Change", ButtonStyle::Secondary) } else { ("Choose", ButtonStyle::Primary) };
        if button(p, ui, Rect::new(rect.right() - 122.0, rect.y + 13.0, 110.0, 32.0), label, style, true) {
            self.speech.choosing = true;
            self.scroll.reset();
        }
        y += 66.0;
        if in_use.is_none() {
            // Nothing else is there to set until something hears.
            y += 26.0;
            let end = self.calls(p, ui, (x, y, w), shell, actions);
            return end;
        }

        let rect = Rect::new(x, y, w, 58.0);
        row(p, rect, (icon::LANGUAGES, None), "You speak", "A model made for it understands it best.", 256.0);
        let anchor = Rect::new(rect.right() - 252.0, rect.y + 9.0, 240.0, 40.0);
        if dropdown(p, ui, anchor, None, language_name(&settings.language), shell.menu_open(Menu::SpeechLanguage)) {
            shell.toggle_menu(Menu::SpeechLanguage, anchor);
        }
        y += 66.0;
        let rect = Rect::new(x, y, w, 58.0);
        row(p, rect, (icon::AUDIO, None), "Microphone", "Opened only while you speak.", 256.0);
        let anchor = Rect::new(rect.right() - 252.0, rect.y + 9.0, 240.0, 40.0);
        let microphone = shell.config.voice.input_device.clone();
        let label = if microphone.is_empty() { "The system's" } else { microphone.as_str() };
        if dropdown(p, ui, anchor, None, label, shell.menu_open(Menu::Microphone)) {
            shell.toggle_menu(Menu::Microphone, anchor);
        }
        y += 66.0 + 26.0;

        p.label("In any program", theme::LABEL, x, y, t.text);
        y += 30.0;
        let about = "Hold them while you speak. Your words are typed where your cursor is.";
        y = self.keys_row(p, ui, (x, y, w), (Keys::Dictate, "Keys to dictate", about), &settings.shortcut);
        if let Some(trouble) = shell.speech.trouble.clone() {
            y = Self::note(p, (x + 4.0, y - 2.0, w - 8.0), &trouble) + 10.0;
        }
        let tapped = "A short press listens until you press again. Off, they only listen while held.";
        if switch(p, ui, y, (icon::LOCK, "Tap to keep listening", tapped), settings.hands_free) {
            settings.hands_free = !settings.hands_free;
        }
        y += 66.0;
        let again = "Types what you dictated last once more.";
        y = self.keys_row(p, ui, (x, y, w), (Keys::Again, "Keys to paste it again", again), &settings.again);
        match self.speech.cleared.take() {
            Some(Keys::Dictate) => settings.shortcut.clear(),
            Some(Keys::Again) => settings.again.clear(),
            None => {}
        }
        let typed = "Off, what you said is only copied, for you to paste.";
        if switch(p, ui, y, (icon::TYPE, "Type it where I am", typed), settings.paste) {
            settings.paste = !settings.paste;
        }
        y += 66.0;
        if settings.paste {
            // A space before the words needs no asking for where the program says what stands there.
            let spaced = if crate::elsewhere::ASKS {
                "Only where a program does not say what stands before the cursor."
            } else {
                "So that what you say next follows on."
            };
            if switch(p, ui, y, (icon::SPACE, "Add a space after it", spaced), settings.space) {
                settings.space = !settings.space;
            }
            y += 66.0;
        }
        let sounds = "A soft click when it starts and stops listening.";
        if switch(p, ui, y, (icon::VOLUME, "Play sounds", sounds), settings.sounds) {
            settings.sounds = !settings.sounds;
        }
        y += 66.0;
        if QUIETS {
            let rect = Rect::new(x, y, w, 58.0);
            let others = "Music and videos while you speak. They come back after.";
            row(p, rect, (icon::VOLUME_LOW, None), "Other sound", others, 256.0);
            let anchor = Rect::new(rect.right() - 252.0, rect.y + 9.0, 240.0, 40.0);
            if dropdown(p, ui, anchor, None, settings.quiet.label(), shell.menu_open(Menu::SpeechQuiet)) {
                shell.toggle_menu(Menu::SpeechQuiet, anchor);
            }
            y += 66.0;
        }
        let shown = "What you say shows in a small bar over the program you are in. Off, at the top.";
        if switch(p, ui, y, (icon::MONITOR, "Show it at the bottom of the screen", shown), settings.below) {
            settings.below = !settings.below;
        }
        y += 66.0 + 26.0;

        p.label("What is written", theme::LABEL, x, y, t.text);
        y += 30.0;
        let fillers = "No \u{201c}uh\u{201d} and \u{201c}um\u{201d}, and no word said twice by accident.";
        if switch(p, ui, y, (icon::ERASER, "Leave out slips", fillers), settings.fillers) {
            settings.fillers = !settings.fillers;
        }
        y += 66.0;
        // In the words of the language that is spoken; the English ones are understood beside them.
        let (line, paragraph) = speech::break_words(&settings.language);
        let breaks = if (line, paragraph) == speech::break_words("en") {
            format!("Say \u{201c}{line}\u{201d}, or \u{201c}{paragraph}\u{201d} for an empty line between.")
        } else {
            format!("Say \u{201c}{line}\u{201d} or \u{201c}{paragraph}\u{201d}. The English words work too.")
        };
        if switch(p, ui, y, (icon::NEW_LINE, "Break the line when I say so", &breaks), settings.breaks) {
            settings.breaks = !settings.breaks;
        }
        y += 66.0;
        let rect = Rect::new(x, y, w, 58.0);
        let tidier = shell.config.connection(&settings.tidy).filter(tidy::can_tidy);
        let sent = if tidier.is_some() {
            "Fixes punctuation and what you corrected aloud. Your words are sent to this provider."
        } else {
            "A model can fix punctuation and what you corrected aloud. Off, nothing leaves this computer."
        };
        row(p, rect, (icon::SPARKLES, None), "Have it tidied by", sent, 256.0);
        let anchor = Rect::new(rect.right() - 252.0, rect.y + 9.0, 240.0, 40.0);
        let label = tidier.as_ref().map_or("Nobody", |connection| connection.name.as_str());
        if dropdown(p, ui, anchor, None, label, shell.menu_open(Menu::TidyProvider)) {
            shell.toggle_menu(Menu::TidyProvider, anchor);
        }
        y += 66.0;
        if let Some(connection) = &tidier {
            // Set in from the rows: it is about the one above it.
            let rect = Rect::new(x + 28.0, y, w - 28.0, 58.0);
            row(
                p,
                rect,
                (icon::ZAP, None),
                "With the model",
                "A quick one is enough, and keeps you waiting least.",
                256.0,
            );
            let anchor = Rect::new(rect.right() - 252.0, rect.y + 9.0, 240.0, 40.0);
            let label = shell.tidy_model_label(connection);
            if dropdown(p, ui, anchor, None, &label, shell.menu_open(Menu::TidyModel)) {
                shell.want_models(connection, actions);
                shell.toggle_menu(Menu::TidyModel, anchor);
            }
            y += 66.0;
        }
        y = self.own_words(p, ui, (x, y + 8.0, w), &mut settings) + 26.0;

        p.label("On this computer", theme::LABEL, x, y, t.text);
        y += 30.0;
        let rect = Rect::new(x, y, w, 58.0);
        let folder = settings.models_folder().map(|folder| folder.display().to_string()).unwrap_or_default();
        let (title, moving) =
            if shell.speech.moving { ("Moving the models", true) } else { ("Models are kept in", false) };
        row(p, rect, (icon::FOLDER, None), title, &folder, 226.0);
        if button(
            p,
            ui,
            Rect::new(rect.right() - 218.0, rect.y + 13.0, 100.0, 32.0),
            "Change",
            ButtonStyle::Secondary,
            !moving,
        ) {
            actions.push(Action::Speech(Speak::PickFolder));
        }
        if button(
            p,
            ui,
            Rect::new(rect.right() - 112.0, rect.y + 13.0, 100.0, 32.0),
            "Open",
            ButtonStyle::Secondary,
            true,
        ) && let Ok(folder) = settings.models_folder()
        {
            // It may not be there before the first download.
            let _ = std::fs::create_dir_all(&folder);
            actions.push(Action::OpenFile(folder));
        }
        y += 66.0;
        let rect = Rect::new(x, y, w, 58.0);
        let kept = "Loaded, the first word needs no wait. It takes memory meanwhile.";
        row(p, rect, (icon::TIMER, None), "Keep the model loaded for", kept, 256.0);
        let anchor = Rect::new(rect.right() - 252.0, rect.y + 9.0, 240.0, 40.0);
        let label = KEPT.iter().find(|(minutes, _)| *minutes == settings.keep).map_or("10 minutes", |(_, label)| label);
        if dropdown(p, ui, anchor, None, label, shell.menu_open(Menu::SpeechKeep)) {
            shell.toggle_menu(Menu::SpeechKeep, anchor);
        }
        y += 66.0;
        let processor = "Slower. For when the graphics card gives trouble, or is busy with something else.";
        if switch(p, ui, y, (icon::CPU, "Listen with processor only", processor), settings.processor) {
            settings.processor = !settings.processor;
        }
        y += 66.0;
        let rect = Rect::new(x, y, w, 58.0);
        let remembered = "To copy again what you said before. Kept in a file on this computer.";
        row(p, rect, (icon::HISTORY, None), "Remember what I dictated", remembered, 256.0);
        let anchor = Rect::new(rect.right() - 252.0, rect.y + 9.0, 240.0, 40.0);
        let label = REMEMBERED.iter().find(|(days, _)| *days == settings.history).map_or("A week", |(_, label)| label);
        if dropdown(p, ui, anchor, None, label, shell.menu_open(Menu::SpeechHistory)) {
            shell.toggle_menu(Menu::SpeechHistory, anchor);
        }
        y += 66.0;
        y = Self::said_before(p, ui, (x, y, w), shell, actions) + 26.0;

        if settings != before {
            shell.config.speech = settings;
            actions.push(Action::SaveConfig);
        }
        self.calls(p, ui, (x, y, w), shell, actions)
    }

    /// A row with the keys `which` at its right: a click on them has the user press others. Returns where
    /// what follows starts.
    fn keys_row(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        (which, title, about): (Keys, &str, &str),
        keys: &str,
    ) -> f32 {
        let t = p.theme;
        let rect = Rect::new(x, y, w, 58.0);
        row(p, rect, (icon::KEYBOARD, None), title, about, 256.0);
        let field = Rect::new(rect.right() - 252.0, rect.y + 9.0, 240.0, 40.0);
        let choosing = self.speech.keys.filter(|(of, _)| *of == which);
        let hovered = ui.hovered(field);
        let lit = ui.anim(id(("keys", title)), f32::from(u8::from(hovered || choosing.is_some())));
        let edge = if choosing.is_some() { t.border_focus } else { mix(t.border_strong, t.border_focus, lit) };
        p.bordered(field, mix(t.bg, t.hover, lit * 0.6), theme::RADIUS_SM, 1.0, edge);
        let mid = field.y + field.h * 0.5;
        let names: Vec<&str> = match choosing {
            Some((_, down)) => down.map(Chord::names).unwrap_or_default(),
            None => keys.split('+').filter(|name| !name.is_empty()).collect(),
        };
        let clear = Rect::new(field.right() - 34.0, field.y + 6.0, 28.0, 28.0);
        if names.is_empty() {
            let words = if choosing.is_some() { "Press the keys" } else { "None: click to choose" };
            let layout = p.layout(words, theme::SMALL, None);
            p.text(&layout, field.x + 12.0, mid - layout.height() * 0.5, t.text_faint);
        } else {
            // Each key as a key.
            let mut at = field.x + 8.0;
            for name in names {
                let layout = p.layout(name, theme::CAPTION, None);
                let cap = Rect::new(at, mid - 12.0, layout.width() + 16.0, 24.0);
                p.bordered(cap, t.surface, 6.0, 1.0, t.border_strong);
                p.text(&layout, cap.x + 8.0, mid - layout.height() * 0.5, t.text);
                at = cap.right() + 5.0;
            }
        }
        let clearing = choosing.is_none() && !keys.is_empty();
        if clearing && icon_button(p, ui, clear, icon::X, true) {
            self.speech.cleared = Some(which);
            self.speech.refused = None;
        } else if hovered && !(clearing && ui.hovered(clear)) {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(field) && choosing.is_none() {
                (self.speech.keys, self.speech.refused) = (Some((which, None)), None);
            }
        }
        // A click anywhere else leaves the keys as they were.
        if choosing.is_some() && ui.pressed && !hovered {
            self.speech.keys = None;
        }
        let mut end = y + 66.0;
        if let Some((_, why)) = self.speech.refused.filter(|(of, _)| *of == which) {
            end = Self::note(p, (x + 4.0, end - 2.0, w - 8.0), why) + 10.0;
        }
        end
    }

    /// The names, words and signs of the user's own: what the model is told to expect, what is written in
    /// the place of what it hears instead, and what is left out. Returns where what follows starts.
    fn own_words(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        settings: &mut speech::Speech,
    ) -> f32 {
        let t = p.theme;
        let adding = self.adding == Adding::Word;
        if Self::heading(p, ui, (x, y, w), "Your names and words", (!adding).then_some("Add a word")) {
            self.add(Adding::Word);
        }
        y += 40.0;
        let mut remove = None;
        for (index, own) in settings.words.iter().enumerate() {
            let rect = Rect::new(x, y, w, 58.0);
            let heard = own.heard.join(", ");
            // What it is called by, and what is done with it.
            let (glyph, name, does) = if own.leaves_out() {
                (icon::ERASER, heard.as_str(), "Left out".to_owned())
            } else if heard.is_empty() {
                (icon::BOOK, own.word.as_str(), "Spelled this way".to_owned())
            } else if own.is_word() {
                (icon::BOOK, own.word.as_str(), format!("Also written for: {heard}"))
            } else {
                (icon::BOOK, own.word.as_str(), format!("Written for: {heard}"))
            };
            row(p, rect, (glyph, None), name, &does, 56.0);
            if icon_button(p, ui, Rect::new(rect.right() - 40.0, rect.y + 15.0, 28.0, 28.0), icon::TRASH, true) {
                remove = Some(index);
            }
            y += 66.0;
        }
        if let Some(index) = remove {
            settings.words.remove(index);
        }
        if settings.words.is_empty() && !adding {
            y = Self::empty(p, (x, y, w), "Names it gets wrong, words of your trade and what to leave out go here.");
        }
        if adding {
            let card = Rect::new(x, y, w, 198.0);
            p.bordered(card, t.surface, theme::RADIUS, 1.0, t.border_focus);
            let field = |at: f32| Rect::new(card.x + 16.0, card.y + at, card.w - 32.0, 42.0);
            let written = "A name, word or sign as it is written, or nothing to leave words out";
            self.field(p, ui, super::settings::NAME, field(16.0), written);
            let word = self.fields.text(super::settings::NAME).split_whitespace().collect::<Vec<_>>().join(" ");
            // A name is heard as itself too; a sign, and what is left out, only as what is said here.
            let instead = if word.chars().any(char::is_alphanumeric) {
                "What is written instead by mistake, with commas (optional)"
            } else {
                "What is written instead, with commas"
            };
            self.field(p, ui, super::settings::URL, field(68.0), instead);
            let heard: Vec<String> = (self.fields.text(super::settings::URL).split(','))
                .map(|heard| heard.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|heard| !heard.is_empty())
                .collect();
            let own = OwnWord { word, heard };
            let by = card.y + 146.0;
            if button(p, ui, Rect::new(card.right() - 216.0, by, 84.0, 34.0), "Cancel", ButtonStyle::Ghost, true) {
                self.add(Adding::Nothing);
            } else if button(
                p,
                ui,
                Rect::new(card.right() - 124.0, by, 108.0, 34.0),
                if own.leaves_out() && own.does() { "Leave out" } else { "Add" },
                ButtonStyle::Primary,
                own.does(),
            ) {
                // One of each: a word by how it is written, what is left out by all of it.
                settings.words.retain(|known| {
                    if own.leaves_out() { *known != own } else { !known.word.eq_ignore_ascii_case(&own.word) }
                });
                settings.words.push(own);
                self.add(Adding::Nothing);
            }
            y += 206.0;
        }
        y
    }

    /// The last things that were dictated, each to copy again, and what forgets them all. Returns where what
    /// follows starts.
    fn said_before(
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        if shell.speech.said.0.is_empty() {
            return y - 8.0;
        }
        let now = atroxabot_core::unix_now();
        let hides = shell.config.streamer;
        for said in shell.speech.said.0.iter().take(LISTED) {
            let rect = Rect::new(x + 28.0, y, w - 28.0, 40.0);
            let hovered = ui.hovered(rect);
            let lit = ui.anim(id(("said", said.at)), f32::from(u8::from(hovered)));
            p.bordered(rect, mix(t.surface, t.hover, lit * 0.6), theme::RADIUS_SM, 1.0, t.border);
            let when = p.layout(&ago(now, said.at), theme::TINY, None);
            // On one line: a line break that was said is a space here.
            let line = if said.text.contains('\n') {
                Cow::Owned(said.text.split_whitespace().collect::<Vec<_>>().join(" "))
            } else {
                Cow::Borrowed(said.text.as_str())
            };
            let mut words = p.layout(&line, theme::SMALL, None);
            words.truncate(p.fonts, rect.w - 70.0 - when.width());
            let at = (rect.x + 12.0, rect.y + (rect.h - words.height()) * 0.5);
            // What was said is nobody else's to read: in streamer mode it shows under the mouse only.
            if hides && !hovered {
                veiled(p, &words, at, t.text_muted);
            } else {
                p.text(&words, at.0, at.1, t.text_muted);
            }
            p.text(&when, rect.right() - 40.0 - when.width(), rect.y + (rect.h - when.height()) * 0.5, t.text_faint);
            icon::draw(p, icon::COPY, (rect.right() - 20.0, rect.y + 20.0), 14.0, mix(t.text_faint, t.text, lit));
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(rect) {
                    actions.push(Action::Copy(said.text.clone()));
                }
            }
            y += 46.0;
        }
        let forget = Rect::new(x + 28.0, y, 150.0, 32.0);
        if button(p, ui, forget, "Forget all of it", ButtonStyle::Ghost, true) {
            shell.speech.said.0.clear();
            actions.push(Action::Speech(Speak::ForgetKept));
        }
        y + 40.0
    }

    /// The models to choose from, in the page's place: those that suit the language best side by side, the
    /// others in a list. Returns where it ends.
    fn models(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let back = Rect::new(x - 8.0, y - 2.0, 78.0, 30.0);
        let hovered = ui.hovered(back);
        let lit = ui.anim(id("voice-back"), f32::from(u8::from(hovered)));
        p.rect(back, fade(t.hover, lit), theme::RADIUS_SM);
        icon::draw(p, icon::CHEVRON_LEFT, (back.x + 15.0, back.y + 15.0), 15.0, mix(t.text_muted, t.text, lit));
        p.label("Voice", theme::LABEL, back.x + 28.0, back.y + 6.0, mix(t.text_muted, t.text, lit));
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(back) {
                (self.speech.choosing, self.speech.all) = (false, false);
                self.scroll.reset();
            }
        }
        let language = shell.config.speech.language.clone();
        let mut y = y + 44.0;
        p.label("Speech model", theme::TITLE, x, y, t.text);
        let anchor = Rect::new(x + w - 220.0, y - 4.0, 220.0, 38.0);
        if dropdown(
            p,
            ui,
            anchor,
            Some(icon::LANGUAGES),
            language_name(&language),
            shell.menu_open(Menu::SpeechLanguage),
        ) {
            shell.toggle_menu(Menu::SpeechLanguage, anchor);
        }
        let about = "It runs on this computer: nothing you say leaves it. Take the one that fits; another is a click.";
        let about = p.layout(about, theme::SMALL, Some(w - 40.0));
        p.text(&about, x, y + 46.0, t.text_muted);
        y += 46.0 + about.height() + 22.0;

        let all = models_for(&language);
        let in_use = shell.config.speech.model.clone();
        let mut deed = None;
        let (gap, best) = (12.0, all.len().min(BEST));
        if best > 0 {
            let card_w = ((w - gap * (BEST as f32 - 1.0)) / BEST as f32).floor();
            let card_h = 318.0;
            for (slot, model) in all.iter().take(best).enumerate() {
                let card = Rect::new(x + slot as f32 * (card_w + gap), y, card_w, card_h);
                let mine = model.id == in_use && shell.speech.installed.contains(&model.id);
                let edge = if mine { t.text } else { t.border };
                p.bordered(card, t.surface, theme::RADIUS, if mine { 1.5 } else { 1.0 }, edge);
                let (left, inner) = (card.x + 16.0, card.w - 32.0);
                let mut name = p.layout(model.name, theme::CARD, None);
                name.truncate(p.fonts, inner);
                p.text(&name, left, card.y + 14.0, t.text);
                // Who made it, which is the way to its page.
                let maker = p.layout(model.maker, theme::TINY, None);
                let about = Rect::new(left - 6.0, card.y + 35.0, maker.width() + 31.0, 22.0);
                let hovered = ui.hovered(about);
                let lit = ui.anim(id(("model-page", model.id)), f32::from(u8::from(hovered)));
                let ink = mix(t.text_faint, t.text, lit);
                p.rect(about, fade(t.hover, lit), theme::RADIUS_SM);
                p.text(&maker, left, card.y + 39.0, ink);
                icon::draw(p, icon::ARROW_OUT, (left + maker.width() + 11.0, card.y + 46.5), 11.0, ink);
                if hovered {
                    ui.cursor = CursorIcon::Pointer;
                    if ui.clicked(about) {
                        deed = Some((*model, Deed::About));
                    }
                }
                ui.tip(id(("about-model", model.id)), about, || {
                    Tip::text(format!("About {} · {}", model.name, model.licence))
                });
                let note = p.layout(model.note, theme::TINY, Some(inner));
                let clip = p.push_clip(Rect::new(left, card.y + 62.0, inner, 54.0).intersect(p.clip()));
                p.text(&note, left, card.y + 62.0, t.text_muted);
                p.set_clip(clip);
                let languages = match model.languages {
                    [(only, _)] => language_name(only).to_owned(),
                    many => many.len().to_string(),
                };
                let (waits, measured) = wait(model, shell);
                let facts = [
                    ("Wait when you stop", waits),
                    ("Wrong words", wrong(model, &language)),
                    ("Languages", languages),
                    ("Your own words", if model.words { "While listening" } else { "Afterwards" }.to_owned()),
                ];
                let mut fy = card.y + 128.0;
                for (what, value) in facts {
                    p.rect(Rect::new(left, fy, inner, 1.0), t.border, 0.0);
                    p.label(what, theme::TINY, left, fy + 8.0, t.text_faint);
                    let value = p.layout(&value, theme::TINY, None);
                    p.text(&value, left + inner - value.width(), fy + 8.0, t.text);
                    fy += 33.0;
                }
                // Whose wait that is: this computer's, or the catalog's laptop's.
                let first = Rect::new(left, card.y + 128.0, inner, 33.0);
                ui.tip(id(("model-wait", model.id)), first, || Tip::text(measured));
                // Both ways the names and words of the Voice page are written the user's way: what differs is when.
                let own = Rect::new(left, fy - 33.0, inner, 33.0);
                ui.tip(id(("own-words", model.id)), own, || {
                    Tip::text(if model.words {
                        "It is told your names and words before it listens"
                    } else {
                        "Your names and words are put right once the text is written"
                    })
                });
                let foot = Rect::new(left, card.bottom() - 50.0, inner, 34.0);
                if let Some(done) = self.model_action(p, ui, foot, model, shell, slot == 0) {
                    deed = Some((*model, done));
                }
            }
            y += card_h + 22.0;
        } else {
            y = Self::empty(p, (x, y, w), "No model for this language yet.");
        }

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
            p.label("On this computer", theme::LABEL, x, y, t.text);
            y += 30.0;
            for &model in &mine {
                deed = self.model_row(p, ui, (x, y, w), model, shell).map(|done| (model, done)).or(deed);
                y += 66.0;
            }
            y += 14.0;
        }

        // The others, when asked for.
        let others: Vec<_> =
            all.iter().skip(best).filter(|model| !mine.iter().any(|mine| mine.id == model.id)).copied().collect();
        let more = others.len();
        if more > 0 {
            let words = if more == 1 { "1 more model".to_owned() } else { format!("{more} more models") };
            let open = Rect::new(x - 8.0, y, p.layout(&words, theme::LABEL, None).width() + 44.0, 30.0);
            let hovered = ui.hovered(open);
            let lit = ui.anim(id("more-models"), f32::from(u8::from(hovered)));
            p.rect(open, fade(t.hover, lit), theme::RADIUS_SM);
            p.label(&words, theme::LABEL, open.x + 8.0, open.y + 6.0, mix(t.text_muted, t.text, lit));
            let chevron = if self.speech.all { icon::CHEVRON_DOWN } else { icon::CHEVRON_RIGHT };
            icon::draw(p, chevron, (open.right() - 16.0, open.y + 15.0), 14.0, mix(t.text_muted, t.text, lit));
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(open) {
                    self.speech.all = !self.speech.all;
                }
            }
            y += 40.0;
            if self.speech.all {
                for model in others {
                    deed = self.model_row(p, ui, (x, y, w), model, shell).map(|done| (model, done)).or(deed);
                    y += 66.0;
                }
            }
        }
        match deed {
            Some((model, Deed::Fetch)) => shell.fetch_model(model, actions),
            Some((model, Deed::Pause)) => actions.push(Action::Speech(Speak::Pause(model))),
            Some((model, Deed::Use)) => shell.use_model(model.id, actions),
            Some((model, Deed::Arm)) => self.speech.armed = Some(model.id),
            Some((model, Deed::Remove)) => {
                self.speech.armed = None;
                shell.remove_model(model, actions);
            }
            Some((model, Deed::About)) => actions.push(Action::OpenLink(model.page())),
            None => {}
        }
        y
    }

    /// A model as a row of a list: what it is, the way to its page, and what can be done with it.
    fn model_row(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        model: &'static SpeechModel,
        shell: &Shell,
    ) -> Option<Deed> {
        let rect = Rect::new(x, y, w, 58.0);
        row(p, rect, (icon::AUDIO, None), model.name, &standing(model, &shell.config.speech.language), 236.0);
        let about = Rect::new(rect.right() - 226.0, rect.y + 15.0, 28.0, 28.0);
        let asked = icon_button(p, ui, about, icon::ARROW_OUT, true);
        ui.tip(id(("about-model", model.id)), about, || Tip::text(format!("{} {}", model.note, model.licence)));
        let foot = Rect::new(rect.right() - 190.0, rect.y + 12.0, 178.0, 34.0);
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
            return button(p, ui, main, "Use", ButtonStyle::Secondary, true).then_some(Deed::Use);
        }
        if let Some(why) = view.failed.get(model.id) {
            let clicked = button(p, ui, rect, "Try again", ButtonStyle::Secondary, true);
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
        let style = if first && view.installed.is_empty() { ButtonStyle::Primary } else { ButtonStyle::Secondary };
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
        let mut settings = Settings::new(super::super::settings::Tab::Voice);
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
