//! A question the agent asks the user (Claude's `AskUserQuestion`): a card
//! over the message box with one question at a time, its options to pick
//! from, and a line for an answer of the user's own. Several questions are
//! steps of one card; the answers go back together.
//!
//! A question's words are laid out as a reply's are ([`Doc::inline_in`]):
//! what they emphasise shows so, and a link, or a file they name that is
//! there, is one to click.
//!
//! A digit picks the option with that number, and the number after the last
//! option puts the caret in the line for an answer of the user's own, as a
//! click there does; the arrows go through all of them. In that line a digit
//! is a digit: an answer can start with one. It wraps and grows with what is
//! written there (Shift+Enter starts a new line), and takes what the user says
//! to it (`place.rs`): Enter and Esc are about that while they speak, as the
//! foot of the card says.
//!
//! The line is an option like the others: it is the answer from the moment
//! the user goes there, not from its first word ([`QuestionForm::own_on`]).
//! Where one answer is given, going to and fro loses nothing: the words stay
//! in the line, faint, while an option is the answer, and the option is the
//! answer again when the line is left empty.

use std::path::{Path, PathBuf};

use arboard::Clipboard;
use atroxabot_core::{Ask, DISMISSED, Verdict};
use serde_json::{Map, Value, json};
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::CursorIcon;

use super::widgets::{Scroll, asking, come_up};
use crate::doc::Doc;
use crate::editor::Editor;
use crate::heard;
use crate::paint::{Painter, Rect, fade};
use crate::text::TextLayout;
use crate::theme;
use crate::ui::{ButtonStyle, DRAG_SCROLL, Ui, button, edit_key, edit_secret, icon, id, move_line, past};

/// The tool whose calls are questions.
pub(super) const TOOL: &str = "AskUserQuestion";
/// Most questions of one card, and most options of one question, that are shown.
const MOST: usize = 8;
/// How tall the line for an answer of the user's own is with one line in it, and how many of them show at
/// most: from there on it scrolls.
const LINE_H: f32 = 38.0;
const MAX_LINES: usize = 6;

/// One question.
struct Question {
    /// Its words, exactly as asked: the answers are filed under them.
    text: String,
    /// A word or two for its step.
    header: String,
    /// What can be picked: each a label and a line about it.
    options: Vec<(String, String)>,
    /// Whether several options may be picked.
    multi: bool,
    /// Whether the answer is a secret (Codex says so): what is typed shows as stars.
    secret: bool,
}

/// The questions in a call's input (JSON text). Whatever is not shaped like
/// one is left out.
fn questions(input: &str) -> Vec<Question> {
    let input = serde_json::from_str::<Value>(input).unwrap_or(Value::Null);
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let list = |value: &Value, key: &str| value.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let question = |asked: &Value| Question {
        text: text(asked, "question"),
        header: text(asked, "header").trim().to_owned(),
        options: list(asked, "options")
            .iter()
            .take(MOST)
            .map(|option| (text(option, "label").trim().to_owned(), text(option, "description").trim().to_owned()))
            .filter(|(label, _)| !label.is_empty())
            .collect(),
        multi: asked.get("multiSelect").and_then(Value::as_bool) == Some(true),
        secret: asked.get("secret").and_then(Value::as_bool) == Some(true),
    };
    list(&input, "questions").iter().take(MOST).map(question).filter(|asked| !asked.text.trim().is_empty()).collect()
}

/// The first question a call asks, in its own words: what a notification says of it.
pub(super) fn first(input: &str) -> String {
    questions(input).into_iter().next().map(|asked| asked.text).unwrap_or_default()
}

/// The user's answers to the questions of one call, as far as given.
pub(super) struct QuestionForm {
    /// The approval (the call) these answer.
    pub ask: String,
    /// The session whose agent asks: another session's may ask under the same id.
    pub session: String,
    questions: Vec<Question>,
    /// The question shown.
    step: usize,
    /// Per question, which options are picked.
    picks: Vec<Vec<bool>>,
    /// Per question, an answer of the user's own.
    others: Vec<Editor>,
    /// Per question, whether the user went for that answer. See [`Self::own_on`].
    own: Vec<bool>,
    /// The option the arrows are at.
    at: Option<usize>,
    /// The caret stands in the line for an answer of the user's own: they
    /// clicked it, pressed its number or wrote there. See [`Self::writes`].
    writing: bool,
    /// The folder the agent that asks works in: the files its questions
    /// name are found from there.
    folder: PathBuf,
    /// The words of a question as they were laid out, and which question's.
    asked: Option<(usize, Doc)>,
    /// The answer of the user's own as it was drawn.
    line: OwnLine,
}

/// How the answer of the user's own was drawn, and how far it is scrolled.
#[derive(Default)]
struct OwnLine {
    /// Of which question, and its text laid out.
    layout: Option<(usize, TextLayout)>,
    scroll: Scroll,
    /// Which question, caret and length the view last followed.
    followed: Option<(usize, usize, usize)>,
    /// The mouse went down in it and marks what it goes over.
    marking: bool,
}

/// What a frame of the card came to.
pub(super) struct Drawn {
    /// The card's top edge.
    pub top: f32,
    /// What to tell the agent, once the user answered or dismissed the card.
    pub verdict: Option<Verdict>,
    /// A link in the question's words that was clicked.
    pub link: Option<String>,
    /// The button that sends was clicked while the user speaks to the card: the answer goes once it is
    /// written, as with Enter.
    pub goes: bool,
    /// The user picked an option in the place of what they were saying.
    pub unsays: bool,
}

/// A radio button or a checkbox at `center`, `on` or not.
fn mark(p: &mut Painter, center: (f32, f32), multi: bool, on: bool) {
    let t = p.theme;
    let frame = Rect::new(center.0 - 8.0, center.1 - 8.0, 16.0, 16.0);
    let radius = if multi { 4.5 } else { 8.0 };
    if on && multi {
        p.rect(frame, t.accent, radius);
        icon::draw(p, icon::CHECK, center, 11.0, t.on_accent);
    } else {
        p.bordered(frame, fade(t.bg, 0.0), radius, 1.5, if on { t.mark } else { t.border_strong });
        if on {
            p.rect(Rect::new(center.0 - 4.0, center.1 - 4.0, 8.0, 8.0), t.mark, 4.0);
        }
    }
}

impl QuestionForm {
    /// The form for the questions `ask` carries, asked by an agent that
    /// works in `folder`; `None` if it carries none that can be shown.
    pub fn new(ask: &Ask, folder: &Path) -> Option<Self> {
        let questions = questions(&ask.input);
        if questions.is_empty() {
            return None;
        }
        Some(Self {
            ask: ask.id.clone(),
            session: String::new(),
            step: 0,
            picks: questions.iter().map(|question| vec![false; question.options.len()]).collect(),
            others: questions.iter().map(|_| Editor::default()).collect(),
            own: vec![false; questions.len()],
            at: None,
            questions,
            writing: false,
            folder: folder.to_owned(),
            asked: None,
            line: OwnLine::default(),
        })
    }

    /// These, asked in `session`.
    pub fn asked_in(mut self, session: &str) -> Self {
        session.clone_into(&mut self.session);
        self
    }

    /// Whether these answer the approval `ask` of `session`.
    pub fn is_of(&self, session: &str, ask: &str) -> bool {
        self.session == session && self.ask == ask
    }

    /// Which question shows.
    pub fn step(&self) -> usize {
        self.step
    }

    /// Whether the answer to the question shown is kept off the screen as it is typed.
    pub fn hides(&self) -> bool {
        self.questions.get(self.step).is_some_and(|question| question.secret)
    }

    /// The line for an answer of the user's own to question `step`.
    pub fn own_answer(&mut self, step: usize) -> Option<&mut Editor> {
        self.others.get_mut(step)
    }

    /// The user said an answer of their own to question `step`: it is in its line.
    pub fn said(&mut self, step: usize) {
        self.typed_in(step);
    }

    /// Has the question's words laid out again: they show differently now
    /// (streamer mode).
    pub fn lay_out_again(&mut self) {
        self.asked = None;
    }

    /// Whether the caret stands in the line for an answer of the user's
    /// own, so that what is typed is written there, a digit too: the user
    /// went there or speaks to it, or there is nothing to pick.
    fn writes(&self) -> bool {
        self.writing || self.writes_only() || self.others.get(self.step).is_some_and(|other| other.heard.is_some())
    }

    /// Whether question `index` is answered in the user's own words, or is about to be: they are in its line
    /// or speak to it. Where only one answer is given, no option is one then.
    fn own_on(&self, index: usize) -> bool {
        let hears = self.others.get(index).is_some_and(|other| other.heard.is_some());
        let only = self.questions.get(index).is_none_or(|question| question.options.is_empty());
        hears || if only { !self.blank(index) } else { self.own.get(index).copied() == Some(true) }
    }

    /// Whether option `option` of question `index` is an answer to it.
    fn is_picked(&self, index: usize, option: usize) -> bool {
        self.picks.get(index).and_then(|picks| picks.get(option)).copied() == Some(true)
            && (self.is_multi(index) || !self.own_on(index))
    }

    /// Whether several options of question `index` may be picked.
    fn is_multi(&self, index: usize) -> bool {
        self.questions.get(index).is_some_and(|question| question.multi)
    }

    /// Whether nothing is written in the line of question `index`.
    fn blank(&self, index: usize) -> bool {
        self.others.get(index).is_none_or(|other| other.text().trim().is_empty())
    }

    /// Puts the caret in the line for an answer of the user's own, which is the answer from here on.
    pub(super) fn enter_line(&mut self) {
        self.writing = true;
        self.at = None;
        if let Some(own) = self.own.get_mut(self.step) {
            *own = true;
        }
    }

    /// Takes the caret out of that line. What is written there stays, and stays an answer only beside others.
    fn leave_line(&mut self) {
        self.writing = false;
        let gives_way = !self.is_multi(self.step) || self.blank(self.step);
        if gives_way && let Some(own) = self.own.get_mut(self.step) {
            *own = false;
        }
        self.unmark();
    }

    /// Nothing is marked in the line: with the caret elsewhere it would be there unseen, for the next key to replace.
    fn unmark(&mut self) {
        if let Some(other) = self.others.get_mut(self.step) {
            other.set_cursor(other.cursor(), false);
        }
    }

    /// Whether the question shown has nothing to pick: its answer is only written.
    fn writes_only(&self) -> bool {
        self.questions.get(self.step).is_none_or(|question| question.options.is_empty())
    }

    /// Shows question `step`. The caret is in its line only where the user's
    /// own words are its answer; a line left empty is none.
    fn turn_to(&mut self, step: usize) {
        if step != self.step {
            if self.blank(self.step) {
                self.leave_line();
            }
            self.step = step;
            self.at = None;
            self.writing = !self.is_multi(step) && self.own_on(step);
        }
    }

    /// The answer to question `index`: the labels picked and what was
    /// typed, joined by commas. `None` while there is neither.
    fn answer(&self, index: usize) -> Option<String> {
        let question = self.questions.get(index)?;
        let options = question.options.iter().enumerate();
        let picked = options.filter(|(option, _)| self.is_picked(index, *option)).map(|(_, (label, _))| label.as_str());
        let own = self.others.get(index).filter(|_| self.own_on(index)).map(|other| other.text().trim());
        let parts: Vec<&str> = picked.chain(own.filter(|own| !own.is_empty())).collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// Whether every question has an answer.
    fn complete(&self) -> bool {
        (0..self.questions.len()).all(|index| self.answer(index).is_some())
    }

    /// Goes to the first question without an answer after the one shown.
    fn next_open(&mut self) {
        let count = self.questions.len();
        let open = (1..=count).map(|ahead| (self.step + ahead) % count).find(|index| self.answer(*index).is_none());
        self.turn_to(open.unwrap_or(self.step));
    }

    /// Picks (or, where several may be, toggles) option `option` of the
    /// question shown. A single pick moves on to the next open question.
    fn pick(&mut self, option: usize) {
        if self.choose(option) && !self.is_multi(self.step) {
            self.next_open();
        }
    }

    /// The same, and stays at the question. Returns whether there is such an option.
    fn choose(&mut self, option: usize) -> bool {
        let multi = self.is_multi(self.step);
        let Some(picks) = self.picks.get_mut(self.step) else { return false };
        let Some(on) = picks.get(option).copied() else { return false };
        if multi {
            picks[option] = !on;
        } else {
            picks.fill(false);
            picks[option] = true;
            // What they were saying gives way to it: see `Drawn::unsays`.
            if let Some(other) = self.others.get_mut(self.step) {
                other.heard = None;
            }
        }
        // The user is at the options, not in the line of their own.
        self.at = None;
        self.leave_line();
        true
    }

    /// An arrow up or down: to the option before or after, and past the last one into the line for an answer
    /// of the user's own, which its first line leaves again. Where one is picked, that is the one it comes to;
    /// where several may be, Space picks it. `false` while the arrow is the line's own.
    pub(super) fn arrow(&mut self, up: bool) -> bool {
        let count = self.questions.get(self.step).map_or(0, |question| question.options.len());
        let to = if self.writes() {
            let first = match &self.line.layout {
                Some((of, layout)) if *of == self.step => {
                    self.others[self.step].cursor() <= layout.caret_at(f32::MAX, 0.0)
                }
                _ => true,
            };
            let hears = self.others.get(self.step).is_some_and(|other| other.heard.is_some());
            if !up || !first || hears || count == 0 {
                return false;
            }
            count - 1
        } else {
            let picked = || (0..count).find(|option| !self.is_multi(self.step) && self.is_picked(self.step, *option));
            match (self.at.or_else(picked), up) {
                (Some(at), true) => at.saturating_sub(1),
                (Some(at), false) => at + 1,
                (None, true) => count - 1,
                (None, false) => 0,
            }
        };
        if to >= count {
            self.enter_line();
        } else if self.is_multi(self.step) {
            self.leave_line();
            self.at = Some(to);
        } else {
            self.choose(to);
        }
        true
    }

    /// Space with the caret in no line: picks the option the arrows are at, where several may be. It writes
    /// nothing: no answer starts with one.
    fn space(&mut self) -> bool {
        if self.writes() {
            return false;
        }
        if let Some(at) = self.at {
            self.choose(at);
            self.at = Some(at);
        }
        true
    }

    /// The answers as the tool's new input: `input` with them filed under
    /// each question's words.
    fn verdict(&self, input: &str) -> Verdict {
        let mut updated =
            serde_json::from_str::<Value>(input).ok().filter(Value::is_object).unwrap_or_else(|| json!({}));
        let answers: Map<String, Value> = (0..self.questions.len())
            .filter_map(|index| Some((self.questions[index].text.clone(), Value::String(self.answer(index)?))))
            .collect();
        updated["answers"] = Value::Object(answers);
        Verdict::Answer(updated.to_string())
    }

    /// Enter, or the button: on to the next open question, or, with every
    /// one answered, the answers to send.
    pub fn advance(&mut self, input: &str) -> Option<Verdict> {
        self.answer(self.step)?;
        if self.complete() {
            return Some(self.verdict(input));
        }
        self.next_open();
        None
    }

    /// Text committed by an input method: an answer of the user's own.
    pub fn insert(&mut self, text: &str) {
        if let Some(other) = self.others.get_mut(self.step) {
            other.insert(text);
        }
        self.typed();
    }

    /// A digit that was pressed, when it is not one to write: an option's
    /// number picks it, and the number after the last option puts the caret
    /// in the line for an answer of the user's own. `false` for anything
    /// else, and in that line, where a digit is a digit.
    fn number(&mut self, typed: &str) -> bool {
        let options = self.questions.get(self.step).map_or(0, |question| question.options.len());
        if self.writes() || typed.len() != 1 {
            return false;
        }
        match typed.parse::<usize>() {
            Ok(digit) if (1..=options).contains(&digit) => self.pick(digit - 1),
            Ok(digit) if digit == options + 1 => self.enter_line(),
            _ => return false,
        }
        true
    }

    /// Backspace in the line for an answer of the user's own with nothing
    /// in it, where there is something to pick: the caret leaves the line,
    /// a digit picks again, and what was picked before is the answer. Returns whether it did.
    fn leaves_line(&mut self) -> bool {
        let empty = self.others.get(self.step).is_none_or(|other| other.text().is_empty());
        let leaves = self.writing && empty && !self.writes_only();
        if leaves {
            self.leave_line();
        }
        leaves
    }

    /// The user typed an answer of their own: the caret is in its line, and
    /// it is the answer.
    fn typed(&mut self) {
        self.typed_in(self.step);
    }

    /// The same in the line of question `step`.
    fn typed_in(&mut self, step: usize) {
        if self.others.get(step).is_none_or(|other| other.text().is_empty()) {
            return;
        }
        if step == self.step {
            self.enter_line();
        } else if let Some(own) = self.own.get_mut(step) {
            *own = true;
        }
    }

    /// A key: a digit picks an option (or, the one after the last, goes to
    /// the line for an answer of the user's own), the arrows go through
    /// them ([`Self::arrow`]), Enter goes on (or sends),
    /// Tab moves between the questions, Esc dismisses, and anything else
    /// writes an answer of the user's own. Returns the answer to give the
    /// agent, once there is one. `input` is the call's input.
    pub fn key(
        &mut self,
        event: &KeyEvent,
        mods: ModifiersState,
        clipboard: &mut Option<Clipboard>,
        input: &str,
    ) -> Option<Verdict> {
        let count = self.questions.len();
        // A digit held with a key that makes a shortcut of it is no pick.
        let alone = !(mods.control_key() || mods.alt_key() || mods.super_key());
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => return Some(Verdict::Deny(DISMISSED.to_owned())),
            Key::Named(NamedKey::Enter) if mods.shift_key() && !self.hides() && self.writes() => {
                self.insert("\n");
            }
            Key::Named(NamedKey::Enter) => return self.advance(input),
            Key::Named(key @ (NamedKey::ArrowUp | NamedKey::ArrowDown))
                if alone && !mods.shift_key() && self.arrow(*key == NamedKey::ArrowUp) => {}
            Key::Named(NamedKey::Space) if alone && self.space() => {}
            // Between the lines of a longer answer.
            Key::Named(key @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) if self.writes() => {
                if let Some((of, layout)) = &self.line.layout
                    && *of == self.step
                    && let Some(own) = self.others.get_mut(self.step).filter(|own| own.heard.is_none())
                {
                    move_line(own, layout, *key == NamedKey::ArrowUp, mods.shift_key());
                }
            }
            Key::Named(NamedKey::Tab) => {
                self.turn_to((self.step + if mods.shift_key() { count - 1 } else { 1 }) % count);
            }
            Key::Character(c) if alone && self.number(c) => {}
            Key::Named(NamedKey::Backspace) if self.leaves_line() => {}
            // With the caret in no line only what writes goes there: nothing erases or moves about in it unseen.
            Key::Named(_) if !self.writes() => {}
            _ => {
                let (secret, writes) = (self.hides(), self.writes());
                let other = self.others.get_mut(self.step)?;
                let before = (!writes).then(|| other.text().to_owned());
                let edit = if secret { edit_secret } else { edit_key };
                edit(other, event, mods, clipboard);
                if before.is_some_and(|before| before == other.text()) {
                    self.unmark();
                } else {
                    self.typed();
                }
            }
        }
        None
    }

    /// Draws the card ending at `bottom`, `width` wide from `x`. Returns
    /// its top edge, once the user answered or dismissed it what to tell
    /// the agent, and a link of the question that was clicked. `input` is
    /// the call's input, `who` who asks, and `said` a line of theirs before
    /// the questions (an MCP server's own words; empty for the agent, whose
    /// questions say it all).
    pub fn draw(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, bottom, width): (f32, f32, f32),
        input: &str,
        (who, said): (&str, &str),
    ) -> Drawn {
        let t = p.theme;
        self.step = self.step.min(self.questions.len().saturating_sub(1));
        let step = self.step;
        let writes = self.writes();
        let Some(question) = self.questions.get(step) else {
            return Drawn { top: bottom, verdict: None, link: None, goes: false, unsays: false };
        };
        // The question's words, laid out once: again for another question, width or scale.
        let room = width - 40.0;
        if self.asked.as_ref().is_none_or(|(of, words)| *of != step || !words.fits(room, p.scale)) {
            let words = Doc::inline_in(p.fonts, &question.text, theme::BODY, (room, p.scale), &self.folder);
            self.asked = Some((step, words));
        }
        let asked_h = self.asked.as_ref().map_or(0.0, |(_, words)| words.height);
        let row_h = |description: &str| if description.is_empty() { 38.0 } else { 50.0 };
        let options_h: f32 = question.options.iter().map(|(_, description)| row_h(description) + 5.0).sum();
        // Their line goes under the head, and the questions move down for it.
        let said = said.trim();
        let lead = if said.is_empty() || question.text.starts_with(said) { 0.0 } else { 18.0 };
        // The answer of the user's own takes as many lines as it needs. The sound of what they say has its
        // room at the end whether they speak or not, so that no word moves as they begin.
        // A secret one shows as stars, as an API key does in the settings: the text itself is only what is sent.
        let own_line = self.others.get(step).map(|own| {
            let room = Some(width - 24.0 - 56.0 - heard::ROOM);
            if question.secret {
                own.masked().lay_out(p, theme::SMALL, room)
            } else {
                own.lay_out(p, theme::SMALL, room)
            }
        });
        let more_h = own_line
            .as_ref()
            .map_or(0.0, |line| (line.line_count().clamp(1, MAX_LINES) - 1) as f32 * line.line_height());
        let height = 50.0 + lead + asked_h + 14.0 + options_h + LINE_H + more_h + 4.0 + 60.0;
        let card = Rect::new(x, bottom - height, width, height);
        let since = p.here();
        asking(p, card);

        icon::draw(p, icon::MESSAGE, (card.x + 25.0, card.y + 25.0), 16.0, t.text);
        p.label(&format!("{who} asks"), theme::LABEL, card.x + 43.0, card.y + 16.0, t.text);
        if lead > 0.0 {
            let mut line = p.layout(said, theme::TINY, None);
            line.truncate(p.fonts, width - 60.0);
            p.text(&line, card.x + 43.0, card.y + 36.0, t.text_faint);
        }
        // Several questions: a step each, at the right of the head.
        let mut jump = None;
        let mut right = card.right() - 16.0;
        for index in (0..self.questions.len()).rev().filter(|_| self.questions.len() > 1) {
            let header = &self.questions[index].header;
            let name = if header.is_empty() { (index + 1).to_string() } else { header.clone() };
            let done = self.answer(index).is_some();
            let chip_w = p.layout(&name, theme::TINY, None).width() + if done { 34.0 } else { 20.0 };
            right -= chip_w;
            let chip = Rect::new(right, card.y + 13.0, chip_w, 24.0);
            let current = index == step;
            let hovered = ui.hovered(chip);
            let fill = if current { t.hover } else { fade(t.hover, f32::from(u8::from(hovered)) * 0.6) };
            p.bordered(chip, fill, 12.0, 1.0, if current { t.border_focus } else { t.border });
            if done {
                icon::draw(p, icon::CHECK, (chip.x + 14.0, chip.y + 12.0), 11.0, t.text_muted);
            }
            let ink = if current { t.text } else { t.text_muted };
            p.label(&name, theme::TINY, chip.x + if done { 23.0 } else { 10.0 }, chip.y + 5.0, ink);
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(chip) {
                    jump = Some(index);
                }
            }
            right -= 6.0;
        }

        let link = match &mut self.asked {
            Some((_, words)) => words.draw(p, ui, (card.x + 20.0, card.y + 48.0 + lead), t.text, true, None).open_link,
            None => None,
        };
        let mut y = card.y + 48.0 + lead + asked_h + 14.0;
        let mut picked = None;
        // The numbers are keys while a digit picks: in the line for an answer of the user's own they are not.
        let picking = 1.0 - ui.anim(id(("question-writes", &self.ask, step)), f32::from(u8::from(writes)));
        let number = |p: &mut Painter, row: Rect, index: usize| {
            if picking > 0.01 {
                let number = p.layout(&(index + 1).to_string(), theme::TINY, None);
                let at = (row.right() - 16.0 - number.width(), row.y + (row.h - number.height()) * 0.5);
                p.text(&number, at.0, at.1, fade(t.text_faint, picking));
            }
        };
        for (index, (label, description)) in question.options.iter().enumerate() {
            let row = Rect::new(card.x + 12.0, y, width - 24.0, row_h(description));
            let on = self.is_picked(step, index);
            let hovered = ui.hovered(row);
            let near = hovered || self.at == Some(index);
            let hover = ui.anim(id(("answer", &self.ask, step, index)), f32::from(u8::from(near)));
            let chosen = ui.anim(id(("answered", &self.ask, step, index)), f32::from(u8::from(on)));
            // No frame around it: a card in a card is one too many.
            p.rect(row, fade(t.hover, 0.35 + (0.4 * hover).max(0.6 * chosen)), theme::RADIUS);
            mark(p, (row.x + 22.0, row.y + if description.is_empty() { 19.0 } else { 18.0 }), question.multi, on);
            let room = row.w - 80.0;
            let mut name = p.layout(label, theme::LABEL, None);
            name.truncate(p.fonts, room);
            if description.is_empty() {
                p.text(&name, row.x + 44.0, row.y + (row.h - name.height()) * 0.5, t.text);
            } else {
                p.text(&name, row.x + 44.0, row.y + 8.0, t.text);
                let mut about = p.layout(description, theme::TINY, None);
                about.truncate(p.fonts, room);
                p.text(&about, row.x + 44.0, row.y + 28.0, t.text_faint);
            }
            number(p, row, index);
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    picked = Some(index);
                }
            }
            y += row.h + 5.0;
        }
        // An answer of the user's own: typing anything writes here, and a click or the line's
        // number puts the caret here, where a digit is written too.
        let other = Rect::new(card.x + 12.0, y, width - 24.0, LINE_H + more_h);
        let hears = self.others.get(step).is_some_and(|own| own.heard.is_some());
        let hears_words = self.others.get(step).is_some_and(Editor::hears_words);
        let own = self.own_on(step);
        let caret = ui.anim(id(("question-line", &self.ask, step)), f32::from(u8::from(own || writes)));
        p.rect(other, fade(t.hover, 0.35 + 0.45 * caret), theme::RADIUS);
        mark(p, (other.x + 22.0, other.y + 19.0), question.multi, own);
        if !question.options.is_empty() {
            number(p, other, question.options.len());
        }
        let (mut entered, mut left) = (false, false);
        if ui.hovered(other) {
            // Beside others its box takes it out again, as theirs do, and the words stay.
            let unticks = question.multi && own && !hears && !self.writes_only() && ui.mouse.0 < other.x + 44.0;
            ui.cursor = if unticks { CursorIcon::Pointer } else { CursorIcon::Text };
            (entered, left) = (ui.pressed && !unticks, ui.pressed && unticks);
        }
        if let (Some(editor), Some(layout)) = (self.others.get_mut(step), own_line) {
            let field = Rect::new(other.x + 44.0, other.y, other.w - 56.0, other.h);
            if self.line.followed.is_some_and(|(of, ..)| of != step) {
                self.line = OwnLine::default();
            }
            // With nothing to pick, or with the caret here, the answer is only typed.
            let hint = if writes { "Type your answer" } else { "Something else: just type" };
            if question.secret {
                let mut shown = editor.masked();
                self.line.draw(p, ui, field, (step, &mut shown), layout, hint, (writes, own));
                editor.follow(&shown);
            } else {
                self.line.draw(p, ui, field, (step, editor), layout, hint, (writes, own));
            }
        }

        let foot = card.bottom() - 46.0;
        let keys = if hears {
            "↵ to go on, esc to cancel"
        } else if question.options.is_empty() {
            "↵ to go on, esc to dismiss"
        } else if writes {
            "↑ to pick instead, ↵ to go on, esc to dismiss"
        } else if self.at.is_some() {
            "Space to pick, ↵ to go on, esc to dismiss"
        } else {
            "↑↓ or 1 to pick, ↵ to go on, esc to dismiss"
        };
        p.label(keys, theme::TINY, card.x + 20.0, foot + 9.0, t.text_faint);
        let answered = self.answer(step).is_some();
        let sends = answered && self.complete();
        let go = Rect::new(card.right() - 16.0 - 124.0, foot, 124.0, 32.0);
        let (mut verdict, mut goes, mut unsays) = (None, false, false);
        if button(
            p,
            ui,
            go,
            if sends || self.questions.len() == 1 { "Send answer  ↵" } else { "Next  ↵" },
            ButtonStyle::Primary,
            answered || hears_words,
        ) {
            if hears {
                goes = true;
            } else {
                verdict = self.advance(input);
            }
        }
        if button(p, ui, Rect::new(go.x - 92.0, foot, 84.0, 32.0), "Dismiss", ButtonStyle::Ghost, true) {
            verdict = Some(Verdict::Deny(DISMISSED.to_owned()));
        }
        if entered {
            self.enter_line();
            ui.last_edit = ui.time;
        } else if left {
            self.leave_line();
            self.own[step] = false;
        }
        if let Some(index) = jump {
            self.turn_to(index);
        }
        if let Some(option) = picked {
            // One answer, not two: with one to pick, the words they were saying give way to it.
            unsays = hears && !self.is_multi(step);
            self.pick(option);
        }
        come_up(p, ui, since, id(("question", &self.ask)));
        Drawn { top: card.y - 6.0, verdict, link, goes, unsays }
    }
}

impl OwnLine {
    /// Draws what `editor` holds, which is `layout`, in `field`: the answer of the user's own to question
    /// `step`. The mouse places the caret and marks, and the view follows the caret in one taller than shows.
    #[allow(clippy::too_many_arguments, reason = "where, what and how; a struct would only rename them")]
    fn draw(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        field: Rect,
        (step, editor): (usize, &mut Editor),
        layout: TextLayout,
        hint: &str,
        (focused, on): (bool, bool),
    ) {
        let t = p.theme;
        let line_h = layout.line_height();
        let above = (LINE_H - line_h) * 0.5;
        let text = Rect::new(field.x, field.y + above, field.w - heard::ROOM, field.h - 2.0 * above);
        // The view goes along with the caret, wherever the keys, the mouse or the words took it.
        self.scroll.finish(ui, layout.height(), text.h);
        let caret = layout.caret(editor.shown_caret());
        let now = Some((step, editor.shown_caret(), editor.shown().len()));
        if self.followed != now {
            self.followed = now;
            self.scroll.reveal(caret.1, caret.1 + line_h, text.h);
            self.scroll.settle();
        }
        let origin = (text.x, text.y - self.scroll.update(ui, ui.hovered(field)));

        // While the user speaks to it, its caret is where the words go.
        if ui.pressed && ui.hovered(field) && editor.heard.is_none() {
            self.marking = true;
        } else if !ui.down {
            self.marking = false;
        }
        if self.marking && ui.clicks < 2 {
            let beyond = past(ui.mouse.1, text.y, text.bottom());
            if !ui.pressed && beyond != 0.0 {
                self.scroll.nudge(beyond * ui.dt * DRAG_SCROLL);
                ui.animating = true;
            }
        }
        if self.marking && (ui.pressed || ui.clicks < 2) {
            let at = layout.caret_at(ui.mouse.0 - origin.0, ui.mouse.1.clamp(text.y, text.bottom() - 1.0) - origin.1);
            editor.set_cursor(at, !ui.pressed || ui.mods.shift_key());
            if ui.pressed && ui.clicks == 2 {
                editor.select_word();
            }
            if ui.pressed {
                ui.last_edit = ui.time;
            }
        }

        let clip = p.push_clip(Rect::new(field.x - 2.0, text.y, field.w + 2.0, text.h));
        if editor.shown().is_empty() {
            let hint = editor.heard.as_ref().map_or(hint, |heard| heard.hint);
            p.label(hint, theme::SMALL, origin.0, origin.1, t.text_faint);
        }
        let selection = editor.selection();
        if focused && !selection.is_empty() && !editor.hears_words() {
            for (x0, x1, y) in layout.selection_spans(selection.start, selection.end, false) {
                p.rect(Rect::new(origin.0 + x0, origin.1 + y, x1 - x0, line_h), t.selection, 2.0);
            }
        }
        if on || focused {
            editor.draw_text(p, &layout, origin);
        } else {
            // Kept for when the user comes back to it, and not what is answered now.
            p.text(&layout, origin.0, origin.1, t.text_faint);
        }
        if focused && ui.caret_visible() {
            let (x, y) = layout.caret(editor.shown_caret());
            p.rect(Rect::new(origin.0 + x, origin.1 + y + line_h * 0.5 - 8.0, 1.5, 16.0), t.mark, 0.0);
        }
        p.set_clip(clip);
        self.scroll.bar(p, ui, Rect::new(field.x, text.y, field.w + 8.0, text.h), layout.height());
        if let Some(heard) = &editor.heard {
            let w = heard::ROOM - 10.0;
            heard.draw(p, ui, Rect::new(field.right() - w, field.bottom() - LINE_H * 0.5 - 13.0, w, 26.0));
        }
        self.layout = Some((step, layout));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::ImageAtlas;
    use crate::text::{Fonts, GlyphAtlas};
    use crate::theme::Scheme;

    fn ask(input: &Value) -> Ask {
        Ask { id: "q".into(), tool: TOOL.into(), input: input.to_string(), ..Ask::default() }
    }

    #[test]
    fn answers_go_back_under_each_question() {
        let input = json!({ "questions": [
            { "question": "How should I format it?", "header": "Format", "multiSelect": false,
              "options": [{ "label": "Summary", "description": "Brief" }, { "label": "Detailed", "description": "" }] },
            { "question": "Which sections?", "header": "Sections", "multiSelect": true,
              "options": [{ "label": "Intro" }, { "label": "End" }, { "nolabel": 1 }] },
        ]});
        let mut form = QuestionForm::new(&ask(&input), Path::new("")).expect("two questions");
        assert!(form.advance(&input.to_string()).is_none(), "nothing answered yet");
        form.pick(1);
        assert_eq!((form.answer(0).as_deref(), form.step), (Some("Detailed"), 1), "one pick, and on to the next");
        form.pick(0);
        form.pick(1);
        form.pick(0);
        assert_eq!(form.answer(1).as_deref(), Some("End"), "several can be picked, and unpicked");
        form.insert("and an appendix");
        assert_eq!(form.answer(1).as_deref(), Some("End, and an appendix"));
        let Some(Verdict::Answer(sent)) = form.advance(&input.to_string()) else {
            panic!("every question is answered")
        };
        let sent: Value = serde_json::from_str(&sent).expect("JSON");
        assert_eq!(
            sent["answers"],
            json!({ "How should I format it?": "Detailed", "Which sections?": "End, and an appendix" })
        );
        assert_eq!(sent["questions"], input["questions"], "the questions go back as they came");

        // Words of the user's own replace a single pick, and a pick replaces them.
        form.step = 0;
        form.insert("as a table");
        assert_eq!(form.answer(0).as_deref(), Some("as a table"));
        form.pick(0);
        assert_eq!(form.answer(0).as_deref(), Some("Summary"));
    }

    /// A frame of `form`'s card, 600 wide from 100 and ending at 500, with the mouse as `ui` has
    /// it: what it draws and what it came to.
    fn frame(form: &mut QuestionForm, ui: &mut Ui, input: &Value) -> (Vec<u8>, Drawn) {
        let fonts = Fonts::load();
        let (mut atlas, mut images) = (GlyphAtlas::default(), ImageAtlas::default());
        let view = Rect::new(0.0, 0.0, 800.0, 600.0);
        ui.begin(1.0, 10.0);
        let mut instances = Vec::new();
        let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, Scheme::Black.palette());
        let drawn = form.draw(&mut p, ui, (100.0, 500.0, 600.0), &input.to_string(), ("Codex", ""));
        ui.end();
        (bytemuck::cast_slice(&instances).to_vec(), drawn)
    }

    /// What the card of `input` draws once `typed` is its answer, and the answer it then sends.
    fn drawn(input: &Value, typed: &str) -> (Vec<u8>, Option<Verdict>) {
        let mut form = QuestionForm::new(&ask(input), Path::new("")).expect("a question");
        form.insert(typed);
        let (instances, _) = frame(&mut form, &mut Ui::default(), input);
        (instances, form.advance(&input.to_string()))
    }

    #[test]
    fn an_answer_of_the_users_own_can_start_with_a_digit() {
        let input = json!({ "questions": [
            { "question": "How many columns?", "options": [{ "label": "Two" }, { "label": "Three" }] },
            { "question": "And rows?", "options": [{ "label": "A few" }] },
        ]});
        let mut form = QuestionForm::new(&ask(&input), Path::new("")).expect("two questions");
        // An option's number picks it.
        assert!(form.number("2"));
        assert_eq!((form.answer(0).as_deref(), form.step), (Some("Three"), 1));
        // The number after the last option is the line's: the caret goes there, and nothing is picked or written.
        form.turn_to(0);
        assert!(form.number("3") && form.writes());
        assert_eq!((form.answer(0), form.others[0].text()), (None, ""), "the answer is what they write now");
        // There a digit is a digit, and what is written takes the pick's place.
        assert!(!form.number("1"), "written, not a pick");
        form.insert("12 of them");
        assert_eq!(form.answer(0).as_deref(), Some("12 of them"));
        // Emptied, the line still has the caret; Backspace once more leaves it, what was picked before is the
        // answer again, and a digit picks.
        form.others[0] = Editor::default();
        assert!(!form.number("1") && form.answer(0).is_none());
        assert!(form.leaves_line() && !form.writes() && !form.leaves_line());
        assert_eq!(form.answer(0).as_deref(), Some("Three"));
        assert!(form.number("1"));
        assert_eq!(form.answer(0).as_deref(), Some("Two"));
        // Another question starts at its options, whatever the last one was left as.
        form.turn_to(0);
        assert!(form.number("3") && form.writes());
        form.turn_to(1);
        assert!(!form.writes());
        // A number that is nobody's is written, as a letter is; so is every one where there is nothing to pick.
        assert!(!form.number("5") && !form.number("x") && !form.number("12"));
        let bare = json!({ "questions": [{ "question": "How many?" }] });
        let mut form = QuestionForm::new(&ask(&bare), Path::new("")).expect("a question");
        assert!(form.writes() && !form.number("1") && !form.leaves_line());
    }

    #[test]
    fn going_to_and_fro_between_an_option_and_the_line_loses_nothing() {
        let input =
            json!({ "questions": [{ "question": "Which?", "options": [{ "label": "This" }, { "label": "That" }] }] });
        let mut form = QuestionForm::new(&ask(&input), Path::new("")).expect("a question");
        let shown = |form: &QuestionForm| (form.is_picked(0, 0), form.is_picked(0, 1), form.own_on(0));
        form.pick(1);
        assert_eq!(shown(&form), (false, true, false));
        // The line is the answer as the user goes there, before a word is written, and as they speak to it.
        form.enter_line();
        assert_eq!((shown(&form), form.answer(0)), ((false, false, true), None));
        assert!(form.leaves_line());
        form.others[0].heard = Some(heard::Heard::default());
        assert_eq!(shown(&form), (false, false, true));
        form.others[0].heard = None;
        assert_eq!(shown(&form), (false, true, false), "they said nothing: it is as it was");
        // An option takes the answer over, and the words wait in the line, where a letter goes on with them.
        form.insert("Neither");
        form.pick(0);
        assert_eq!((shown(&form), form.answer(0).as_deref()), ((true, false, false), Some("This")));
        assert!(!form.writes() && form.number("2"), "a digit picks, whatever stands in the line");
        form.insert(" of them");
        assert_eq!((shown(&form), form.answer(0).as_deref()), ((false, false, true), Some("Neither of them")));
    }

    #[test]
    fn the_arrows_go_through_the_options_and_the_line() {
        let ask_for = |multi: bool| {
            let options = json!([{ "label": "This" }, { "label": "That" }]);
            let input = json!({ "questions": [
                { "question": "Which?", "options": options, "multiSelect": multi },
                { "question": "And?", "options": options },
            ]});
            (QuestionForm::new(&ask(&input), Path::new("")).expect("two questions"), input)
        };
        let (mut form, input) = ask_for(false);
        let answers = |form: &mut QuestionForm, ways: &[bool]| -> Vec<Option<String>> {
            let answer = |up: &bool| {
                assert!(form.arrow(*up));
                form.answer(0)
            };
            ways.iter().map(answer).collect()
        };
        let some = |label: &str| Some(label.to_owned());
        let (up, down) = (true, false);
        let went = answers(&mut form, &[down, down, down, up, up, up]);
        assert_eq!(went, [some("This"), some("That"), None, some("That"), some("This"), some("This")]);
        assert_eq!(form.step, 0, "it stays at the question until Enter");
        // In the line only its first line leaves it, and what is written stays there.
        form.insert("One\nTwo");
        frame(&mut form, &mut Ui::default(), &input);
        assert!(!form.arrow(up) && !form.arrow(down), "the caret is on the second line");
        form.others[0].set_cursor(1, false);
        assert!(form.arrow(up) && !form.writes());
        assert_eq!((form.answer(0), form.others[0].text()), (some("That"), "One\nTwo"));
        assert!(form.arrow(down) && form.writes());
        assert_eq!(form.answer(0), some("One\nTwo"));

        // Where several may be picked they only go there, and Space picks.
        let (mut form, _) = ask_for(true);
        assert!(form.space() && form.answer(0).is_none(), "at none of them there is nothing to pick");
        assert_eq!(answers(&mut form, &[down, down]), [None, None]);
        assert!(form.space());
        assert_eq!((form.answer(0), form.at), (some("That"), Some(1)));
        assert!(form.arrow(down) && form.writes() && !form.space(), "in the line it is written");
        form.insert("a third");
        assert!(form.arrow(up) && form.space());
        assert_eq!(form.answer(0), some("a third"), "words beside the others stay an answer");
    }

    #[test]
    fn where_several_may_be_picked_the_lines_box_takes_it_out_and_keeps_the_words() {
        let input =
            json!({ "questions": [{ "question": "Which?", "multiSelect": true, "options": [{ "label": "This" }] }] });
        let mut form = QuestionForm::new(&ask(&input), Path::new("")).expect("a question");
        form.pick(0);
        form.insert("and that");
        assert_eq!(form.answer(0).as_deref(), Some("This, and that"));
        let mut ui = Ui::default();
        // Its box is 34 in from the card's side, and its middle 85 over the card's end.
        for answer in ["This", "This, and that"] {
            ui.mouse = (134.0, 500.0 - 85.0);
            ui.press(ui.time + 10.0);
            frame(&mut form, &mut ui, &input);
            assert_eq!(form.answer(0).as_deref(), Some(answer));
        }
    }

    #[test]
    fn a_click_in_the_line_puts_the_caret_there() {
        let input =
            json!({ "questions": [{ "question": "Which?", "options": [{ "label": "This" }, { "label": "That" }] }] });
        let mut form = QuestionForm::new(&ask(&input), Path::new("")).expect("a question");
        let mut ui = Ui::default();
        let (picking, _) = frame(&mut form, &mut ui, &input);
        assert!(!form.writes());
        // The line is the last row over the foot: its middle is 85 over the card's end.
        ui.mouse = (400.0, 500.0 - 85.0);
        ui.press(10.0);
        frame(&mut form, &mut ui, &input);
        assert!(form.writes(), "a press in the line is where the user writes");
        // The numbers are no keys there, so they are not shown; a click on an option is back at them.
        ui.mouse = (0.0, 0.0);
        ui.down = false;
        let (writing, _) = frame(&mut form, &mut ui, &input);
        assert!(writing != picking);
        form.pick(1);
        let (picked, _) = frame(&mut form, &mut ui, &input);
        assert!(!form.writes() && picked != writing);
    }

    #[test]
    fn a_longer_answer_wraps_and_the_card_grows_with_it() {
        let input = json!({ "questions": [{ "question": "Which?", "options": [{ "label": "This" }] }] });
        let mut form = QuestionForm::new(&ask(&input), Path::new("")).expect("a question");
        let mut ui = Ui::default();
        let empty = frame(&mut form, &mut ui, &input).1.top;
        form.insert("One line.");
        assert_eq!(frame(&mut form, &mut ui, &input).1.top.to_bits(), empty.to_bits(), "one line takes no more room");
        form.insert("\nAnd a second.");
        let two = frame(&mut form, &mut ui, &input).1.top;
        assert!(two < empty, "the card grows upwards");
        // Many lines: it stops growing, and the view is at the caret.
        form.insert(&"\nOne more.".repeat(30));
        let many = frame(&mut form, &mut ui, &input).1.top;
        let line = empty - two;
        assert!((empty - many - line * (MAX_LINES - 1) as f32).abs() < 0.01);
        assert!(form.line.scroll.at_end());
        form.others[0].set_cursor(0, false);
        frame(&mut form, &mut ui, &input);
        assert!(!form.line.scroll.at_end(), "back at the start with the caret");
        assert_eq!(form.answer(0).map(|own| own.lines().count()), Some(32), "and all of it is the answer");
    }

    #[test]
    fn while_the_user_speaks_the_button_sends_what_they_say_and_an_option_takes_its_place() {
        let one = json!({ "question": "Which?", "options": [{ "label": "This" }] });
        let mut many = one.clone();
        many["multiSelect"] = json!(true);
        for (question, gives_way) in [(one, true), (many, false)] {
            let input = json!({ "questions": [question] });
            let mut form = QuestionForm::new(&ask(&input), Path::new("")).expect("a question");
            let hearing = heard::Heard { sure: "Neither".into(), listening: true, ..heard::Heard::default() };
            form.others[0].heard = Some(hearing);
            let mut ui = Ui::default();
            // A click is a press and letting go, on the same spot. The card is 600 wide from 100, and ends at 500.
            let mut click = |form: &mut QuestionForm, at: (f32, f32)| {
                ui.mouse = at;
                ui.press(ui.time + 10.0);
                frame(form, &mut ui, &input);
                (ui.down, ui.pressed, ui.released) = (false, false, true);
                let drawn = frame(form, &mut ui, &input).1;
                ui.released = false;
                drawn
            };
            let sent = click(&mut form, (100.0 + 600.0 - 60.0, 500.0 - 30.0));
            assert!(sent.goes && sent.verdict.is_none() && !sent.unsays, "it goes once it is written");
            // The option is the row above the line: 43 further up.
            let picked = click(&mut form, (400.0, 500.0 - 85.0 - 43.0));
            assert_eq!((picked.unsays, picked.goes), (gives_way, false));
            assert_eq!(form.answer(0).as_deref(), Some("This"));
        }
    }

    #[test]
    fn a_file_the_question_names_is_a_link() {
        let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join("Inter-LICENSE.txt");
        let named = page.to_string_lossy().into_owned();
        // As an agent writes it into a question: in full, in a sentence.
        let input = json!({ "questions": [{ "question": format!("{named} is the licence. Keep it?") }] });
        let mut form = QuestionForm::new(&ask(&input), Path::new("")).expect("a question");
        let mut ui = Ui::default();
        let (_, drawn) = frame(&mut form, &mut ui, &input);
        assert_eq!(drawn.link, None, "nothing was clicked");
        // Its words start 20 in from the card's side and 48 under its top.
        let card_top = drawn.top + 6.0;
        ui.mouse = (100.0 + 20.0 + 30.0, card_top + 48.0 + 8.0);
        ui.press(10.0);
        let (_, drawn) = frame(&mut form, &mut ui, &input);
        assert_eq!(drawn.link, None, "held, not clicked yet");
        (ui.down, ui.released) = (false, true);
        let (_, drawn) = frame(&mut form, &mut ui, &input);
        assert_eq!(drawn.link, Some(named), "the file in full, whatever the folder");
        // In the card's head there is nothing to click.
        ui.mouse = (100.0 + 20.0 + 30.0, card_top + 20.0);
        ui.press(11.0);
        (ui.down, ui.released) = (false, true);
        assert_eq!(frame(&mut form, &mut ui, &input).1.link, None);
        // A question that names nothing is drawn as its plain words were.
        let plain = json!({ "questions": [{ "question": "Keep it?" }] });
        let mut form = QuestionForm::new(&ask(&plain), Path::new("")).expect("a question");
        assert!(frame(&mut form, &mut Ui::default(), &plain).1.link.is_none());
    }

    #[test]
    fn a_secret_answer_shows_as_stars_and_is_sent_as_typed() {
        let asked = |secret: bool| json!({ "questions": [{ "question": "The token?", "secret": secret }] });
        let (secret, sent) = drawn(&asked(true), "hunter2");
        let (stars, _) = drawn(&asked(false), "*******");
        let (clear, _) = drawn(&asked(false), "hunter2");
        assert!(secret == stars, "what is typed is drawn as a star each");
        assert!(secret != clear, "and not as it was typed");
        let Some(Verdict::Answer(sent)) = sent else { panic!("an answer") };
        let sent: Value = serde_json::from_str(&sent).expect("JSON");
        assert_eq!(sent["answers"]["The token?"], "hunter2", "the agent gets the answer itself");
    }

    #[test]
    fn what_is_not_a_question_is_not_shown() {
        for input in [json!(null), json!({ "questions": "many" }), json!({ "questions": [{ "question": "  " }, 7] })] {
            assert!(QuestionForm::new(&ask(&input), Path::new("")).is_none(), "{input}");
        }
        let bare = json!({ "questions": [{ "question": "Name?" }] });
        let mut form = QuestionForm::new(&ask(&bare), Path::new("")).expect("a question without options is still one");
        form.insert("Ada");
        assert!(matches!(form.advance("not json"), Some(Verdict::Answer(sent)) if sent.contains("\"Name?\":\"Ada\"")));
    }
}
