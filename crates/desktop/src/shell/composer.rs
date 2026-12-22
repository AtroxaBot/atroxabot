//! The composer: the text field (with input-method preedit), and under it
//! a paperclip for files to send along, the agent's model and send. Typing
//! a slash lists the commands and skills a message can start with. A tool
//! call waiting for approval sits on top of it, where the answer is one key
//! away.

use std::collections::HashMap;

use arboard::Clipboard;
use atroxabot_core::attach::media_type;
use atroxabot_core::skills::short_name;
use atroxabot_core::speech::{Speech, after, fitted};
use atroxabot_core::{Agent, Ask, Connection, ConnectionKind, Verdict};
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::CursorIcon;

use super::lead::Facing;
use super::menu::{Menu, effort_label, folder_name};
use super::question::{self, QuestionForm};
use super::thread::Thread;
use super::widgets::{Scroll, asking, come_up};
use super::{Account, AcpAccount, Shell};
use crate::app::Action;
use crate::editor::Editor;
use crate::paint::{Painter, Rect, fade, mix};
use crate::text::{Run, Style, TextLayout};
use crate::theme;
use crate::ui::{ButtonStyle, DRAG_SCROLL, Ui, button, edit_key, icon, icon_button, id, move_line, past};

/// Height of a row in the list of commands a slash opens, and how many rows it shows.
const ROW: f32 = 38.0;
const SHOWN: usize = 7;
/// Draws what stands before a row of such a list: which row, and where its middle is.
type RowMark<'a> = &'a dyn Fn(&mut Painter, usize, (f32, f32));
/// The composer grows up to this many lines, then scrolls.
const MAX_LINES: usize = 8;
/// How many of a session's earlier messages the up arrow goes back through.
const RECALLED: usize = 50;

/// The message being written.
#[derive(Default)]
pub(super) struct Composer {
    /// Its text.
    pub editor: Editor,
    /// Files that go with it, by path.
    pub files: Vec<String>,
    /// The command picked in the list a slash opens.
    slash: usize,
    /// Esc put that list away, until the slash is gone again.
    slash_off: bool,
    /// The file picked in the list an `@` opens.
    mention: usize,
    /// Esc put that list away, until the `@` word is left.
    mention_off: bool,
    /// Where the `@` word begins that the files were last listed for.
    listed_at: Option<usize>,
    /// The folder whose files that list offers, and each of them as it is
    /// written and in lowercase, to search.
    listing: (String, Vec<(String, String)>),
    /// Where the message box was drawn: the list hangs over it.
    card: Rect,
    /// Text an input method is composing at the caret, with its cursor.
    pub preedit: Option<(String, Option<(usize, usize)>)>,
    /// Where the caret was drawn, for the input method's window.
    pub caret: Option<Rect>,
    /// A draft taller than the box scrolls: with the wheel or its bar, and to the caret as it moves.
    scroll: Scroll,
    /// Where the caret was, in a text how long, when the view last went to it: the view follows
    /// the caret only when one of them changes, so the wheel can look elsewhere in the draft.
    followed: Option<(usize, usize)>,
    selecting: bool,
    /// Last frame's layout and origin, for moving the caret by lines.
    layout: Option<(TextLayout, (f32, f32))>,
    /// Whose message is being written: a session's id, or [`next_of`] an
    /// agent; empty until the shell first says.
    owner: String,
    /// What was written for the others and not sent, by owner.
    drafts: HashMap<String, Draft>,
    /// The earlier message the up arrow brought back: how far back it is
    /// (0 for the last one sent) and its words. It counts only while the
    /// box still holds exactly those words.
    recalled: Option<(usize, String)>,
}

/// A message written for one session (or an agent's next one) and not
/// sent, put aside while another is open.
#[derive(Default)]
struct Draft {
    editor: Editor,
    files: Vec<String>,
}

/// The owner of what is written for `agent`'s next session, before it has one.
pub(super) fn next_of(agent: &str) -> String {
    // Session ids are file-name safe, so they never hold a colon.
    format!("new:{agent}")
}

/// Whose message the box holds on the page of a lead that has no session yet.
pub(super) fn lead_of(agent: &str) -> String {
    format!("lead:{agent}")
}

/// Puts what the user said into `editor`, at its caret, set apart from the words around it and without its
/// capital where a sentence goes on there (`how` the user speaks says which capitals are a word's own).
/// What is marked there is written over, as by a key.
pub(super) fn insert_said(editor: &mut Editor, text: &str, how: &Speech) {
    if text.is_empty() {
        return;
    }
    let marked = editor.selection();
    let (before, behind) = (&editor.text()[..marked.start], &editor.text()[marked.end..]);
    let text = fitted(text, before, how);
    let lead = after(before, &text);
    let trail = if behind.chars().next().is_some_and(char::is_alphanumeric) { " " } else { "" };
    editor.insert(&format!("{lead}{text}{trail}"));
}

impl Composer {
    /// An editing key (Enter and Escape are the shell's).
    pub fn key(&mut self, event: &KeyEvent, mods: ModifiersState, clipboard: &mut Option<Clipboard>) {
        match &event.logical_key {
            Key::Named(NamedKey::Enter) => self.editor.insert("\n"),
            Key::Named(key @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) => {
                if let Some((layout, _)) = &self.layout {
                    move_line(&mut self.editor, layout, *key == NamedKey::ArrowUp, mods.shift_key());
                }
            }
            _ => {
                edit_key(&mut self.editor, event, mods, clipboard);
            }
        }
    }

    /// Text committed by an input method.
    pub fn commit(&mut self, text: &str) {
        self.preedit = None;
        self.editor.insert(text);
    }

    /// What is written before the caret of the message that shows.
    pub fn before_the_caret(&self) -> &str {
        &self.editor.text()[..self.editor.cursor()]
    }

    /// Puts what the user said into the message written for `owner` ([`insert_said`]).
    pub fn dictated(&mut self, owner: &str, text: &str, how: &Speech) {
        if text.is_empty() {
            return;
        }
        let shown = self.owner == owner || self.owner.is_empty();
        let editor =
            if shown { &mut self.editor } else { &mut self.drafts.entry(owner.to_owned()).or_default().editor };
        // Nothing that is marked in a message is written over: only typing does that.
        let at = editor.cursor();
        editor.set_cursor(at, false);
        insert_said(editor, text, how);
    }

    /// Shows the message being written for `owner`, putting aside the one
    /// shown until now (its text, caret and files) for when it is back.
    pub fn show(&mut self, owner: &str) {
        if self.owner == owner {
            return;
        }
        let previous = std::mem::replace(&mut self.owner, owner.to_owned());
        // Written before anyone owned it: it is the first owner's.
        if previous.is_empty() {
            return;
        }
        let draft = Draft { editor: std::mem::take(&mut self.editor), files: std::mem::take(&mut self.files) };
        if !draft.editor.text().is_empty() || !draft.files.is_empty() {
            self.drafts.insert(previous, draft);
        }
        let Draft { editor, files } = self.drafts.remove(owner).unwrap_or_default();
        (self.editor, self.files) = (editor, files);
        (self.preedit, self.layout, self.followed, self.selecting) = (None, None, None, false);
        self.scroll.reset();
        (self.slash, self.slash_off, self.mention, self.mention_off, self.listed_at) = (0, false, 0, false, None);
        self.recalled = None;
    }

    /// The up or down arrow in the message box, as a terminal takes them:
    /// in an empty box, up brings back the last of `sent` (the session's
    /// earlier messages, the newest first); while the box shows one of them
    /// unchanged, up goes further back and down comes forward again, to the
    /// empty box in the end. Returns whether the key was taken: once the
    /// user changes what was brought back, or writes something of their own,
    /// the arrows move the caret as ever.
    pub fn recall(&mut self, older: bool, sent: &[&str]) -> bool {
        let at = self.recalled.as_ref().filter(|(_, shown)| shown == self.editor.text()).map(|(at, _)| *at);
        let blank = self.is_blank();
        let next = match (at, older) {
            (Some(at), true) => at + 1,
            (Some(0), false) => {
                self.editor.take();
                self.recalled = None;
                return true;
            }
            (Some(at), false) => at - 1,
            (None, true) if blank => 0,
            (None, _) => {
                self.recalled = None;
                return false;
            }
        };
        match sent.get(next) {
            Some(message) => {
                self.editor.take();
                self.editor.insert(message);
                self.recalled = Some((next, (*message).to_owned()));
                true
            }
            // Nothing older: the oldest stays. In an empty box with nothing sent, the key is the caret's.
            None => at.is_some(),
        }
    }

    /// Drops what was written for `owner`, a session that is gone.
    pub fn forget(&mut self, owner: &str) {
        self.drafts.remove(owner);
        if self.owner == owner {
            self.editor.take();
            self.files.clear();
        }
    }

    /// Whether nothing is written in the message that shows.
    pub fn is_blank(&self) -> bool {
        self.editor.text().is_empty() && self.preedit.is_none()
    }

    /// Puts a message that was not sent back, before what is being written.
    pub fn restore(&mut self, text: &str, files: Vec<String>) {
        put_back(&mut self.editor, &mut self.files, text, files);
    }

    /// The same in the message written for `owner`, whichever shows.
    pub fn give_back(&mut self, owner: &str, text: &str, files: Vec<String>) {
        if self.owner == owner || self.owner.is_empty() {
            self.restore(text, files);
        } else {
            let draft = self.drafts.entry(owner.to_owned()).or_default();
            put_back(&mut draft.editor, &mut draft.files, text, files);
        }
    }
}

/// Puts `text` and `files` before what a message being written holds.
fn put_back(editor: &mut Editor, held: &mut Vec<String>, text: &str, files: Vec<String>) {
    let draft = editor.take();
    let joined = match (text.trim().is_empty(), draft.trim().is_empty()) {
        (_, true) => text.to_owned(),
        (true, false) => draft,
        (false, false) => format!("{text}\n\n{draft}"),
    };
    // Put back, not written: undo does not take it away again.
    editor.set(&joined);
    let files: Vec<String> = files.into_iter().filter(|file| !held.contains(file)).collect();
    held.splice(0..0, files);
}

/// Draws what the agent guesses the user writes next, in the empty message
/// box at `(x, y)`, `width` wide: the words where the user's would be, a
/// shade lighter than text, then the key that takes them. It fades in as it
/// arrives. Only the key takes them: the cap is no button, so a click that
/// only means to put the caret in the box never takes the guess.
fn draw_suggestion(p: &mut Painter, ui: &mut Ui, guess: &str, (x, y, width): (f32, f32, f32), line_h: f32) {
    let t = p.theme;
    let key = p.layout("Tab", theme::TINY, None);
    let key_w = key.width() + 14.0;
    // One line: what does not fit ends in an ellipsis, the key stays in view.
    let mut words = p.layout(guess, theme::BODY, None);
    words.truncate(p.fonts, width - key_w - 12.0);
    let shown = ui.appear(id(("suggestion", guess)));
    p.text(&words, x, y, fade(mix(t.text_faint, t.text_muted, 0.55), shown));
    let cap = Rect::new(x + words.width() + 10.0, y + ((line_h - 20.0) * 0.5).round(), key_w, 20.0);
    p.bordered(cap, fade(mix(t.surface, t.hover, 0.5), shown), 5.0, 1.0, fade(t.border_strong, shown));
    p.text(&key, cap.x + 7.0, cap.y + ((cap.h - key.height()) * 0.5).round(), fade(t.text_muted, shown));
}

impl Shell {
    /// What `agent` thinks with on `connection`, as the message box says it: its model, and how
    /// hard it thinks for a model that takes an effort.
    pub(super) fn thinks_with(&self, connection: &Connection, agent: &Agent) -> String {
        let model = self.model_in_use(connection, &agent.model);
        let effort = Self::effort_in_use(connection.kind, &model, &agent.effort);
        if effort.is_empty() { model.label } else { format!("{} · {}", model.label, effort_label(&effort)) }
    }

    /// Whether Claude and Codex accounts guess the user's next message after a turn.
    pub fn suggesting(&self) -> bool {
        !self.config.hide_suggestions
    }

    /// Turns the guessing on or off. Off, what was guessed goes at once; a
    /// running Claude Code goes on guessing until the session's next message,
    /// which starts one without it (`Thread::guessing`), and is not shown meanwhile.
    /// Codex guesses only when asked (`Shell::asks_for_a_guess`), so it stops at once.
    pub(super) fn set_suggesting(&mut self, on: bool) {
        self.config.hide_suggestions = !on;
        if !on {
            for thread in self.threads.values_mut() {
                thread.suggestion = None;
            }
        }
    }

    /// What the agent guesses the user writes next, while the message box
    /// would show it: the open session is between turns on a Claude or Codex
    /// account, nothing is written or attached, and nothing else waits for an answer.
    pub(super) fn suggestion_shown(&self) -> Option<&str> {
        let thread = self.thread().filter(|thread| thread.loaded && !thread.busy && thread.asks.is_empty())?;
        let guess = thread.suggestion.as_deref().filter(|_| self.suggesting())?;
        let composer = &self.composer;
        let empty = composer.editor.text().is_empty() && composer.files.is_empty() && composer.preedit.is_none();
        let guesses = self.agent_in_use().is_some_and(|agent| {
            let kind = self.config.connection(&agent.connection).map(|connection| connection.kind);
            matches!(kind, Some(ConnectionKind::ClaudeAgent | ConnectionKind::Codex))
        });
        (empty && guesses && self.renaming.is_none() && self.call.is_none()).then_some(guess)
    }

    /// Writes the guess into the message box, to send or change; it is
    /// taken, so it does not come back once the box is emptied.
    pub(super) fn take_suggestion(&mut self) {
        let Some(guess) = self.suggestion_shown().map(str::to_owned) else { return };
        self.drop_suggestion();
        self.composer.editor.insert(&guess);
    }

    /// Puts the guess away.
    pub(super) fn drop_suggestion(&mut self) {
        if let Some(thread) = self.thread_mut() {
            thread.suggestion = None;
        }
    }

    /// Draws the composer at the foot of `canvas`, with a pending approval
    /// above it. Returns the top edge of what it drew.
    pub(super) fn draw_composer(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        canvas: Rect,
        agent: &Agent,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let width = theme::COLUMN_WIDTH.min(canvas.w - 48.0);
        let x = canvas.x + ((canvas.w - width) * 0.5).round();
        let (pad, top_pad, toolbar_h) = (16.0, 14.0, 48.0);
        let text_w = width - 2.0 * pad;
        let elsewhere = self.renaming.is_some() || self.answering() || self.finding();
        let typing = ui.focused && self.menu.is_none() && self.modal.is_none() && !elsewhere;
        let guess = self.suggestion_shown().map(str::to_owned);
        // What the user says stands at the caret as it is heard, like what an input method composes.
        let speaking = self.speaking_to_the_box();
        let live = self.live_words();
        let (works, color) = (self.thread().is_some_and(Thread::works), Self::color_of(agent));
        let composer = &mut self.composer;

        // With an input method composing, show its text at the caret.
        let cursor = composer.editor.cursor();
        let (shown, preedit, changing) = match (&composer.preedit, &live) {
            (Some((text, _)), _) => {
                let mut shown = composer.editor.text().to_owned();
                shown.insert_str(cursor, text);
                (shown, Some(cursor..cursor + text.len()), None)
            }
            (None, Some(live)) => {
                let mut shown = composer.editor.text().to_owned();
                shown.insert_str(cursor, &live.guess);
                shown.insert_str(cursor, &live.sure);
                let (sure, end) = (cursor + live.sure.len(), cursor + live.sure.len() + live.guess.len());
                (shown, Some(cursor..end), Some(sure..end))
            }
            (None, None) => (composer.editor.text().to_owned(), None, None),
        };
        // What may still change is fainter than what will not.
        let layout = match &changing {
            Some(range) if !range.is_empty() => {
                let faint = Run { ink: 1, ..Run::plain(theme::BODY.font) };
                TextLayout::rich(p.fonts, &shown, &[(range.clone(), faint)], theme::BODY, Some(text_w), p.scale)
            }
            _ => p.layout(&shown, theme::BODY, Some(text_w)),
        };
        let line_h = layout.line_height();
        let visible_h = layout.line_count().clamp(1, MAX_LINES) as f32 * line_h;
        let card_h = top_pad + visible_h + toolbar_h;
        let card = Rect::new(x, canvas.bottom() - 16.0 - card_h, width, card_h);
        composer.card = card;
        let text_area = Rect::new(card.x + pad, card.y + top_pad, text_w, visible_h);

        // Keep the caret inside the visible part of a tall draft.
        let caret_byte = preedit.as_ref().map_or(cursor, |range| {
            let within =
                composer.preedit.as_ref().and_then(|(_, c)| *c).map_or(range.end - range.start, |(_, end)| end);
            range.start + within
        });
        let (caret_x, caret_y) = layout.caret(caret_byte);
        composer.scroll.finish(ui, layout.height(), visible_h);
        if composer.followed != Some((caret_byte, shown.len())) {
            composer.followed = Some((caret_byte, shown.len()));
            composer.scroll.reveal(caret_y, caret_y + line_h, visible_h);
            composer.scroll.settle();
        }
        // The bar sits in the padding at the right of the text.
        let bar_area = Rect::new(text_area.x, text_area.y, text_area.w + pad, visible_h);
        let text_zone = Rect::new(card.x, text_area.y - 4.0, card.w, text_area.h + 8.0);
        let offset = composer.scroll.update(ui, ui.hovered(text_zone));
        let origin = (text_area.x, text_area.y - offset);
        composer.caret = Some(Rect::new(origin.0 + caret_x, origin.1 + caret_y, 2.0, line_h));

        // Mouse: click to place the caret, drag to select. Past the top or the bottom of what shows, the
        // line at that edge is marked to, and the draft scrolls on under it.
        let (first, last) = (text_area.y, text_area.bottom() - 1.0);
        let hit = |ui: &Ui| layout.caret_at(ui.mouse.0 - origin.0, ui.mouse.1.clamp(first, last) - origin.1);
        let beyond = past(ui.mouse.1, first, last);
        if composer.selecting && !ui.pressed && ui.down && ui.clicks < 2 && beyond != 0.0 {
            composer.scroll.nudge(beyond * ui.dt * DRAG_SCROLL);
            ui.animating = true;
        }
        if ui.hovered(text_zone) {
            ui.cursor = CursorIcon::Text;
            if ui.pressed && preedit.is_none() {
                composer.editor.set_cursor(hit(ui), ui.mods.shift_key());
                if ui.clicks == 2 {
                    composer.editor.select_word();
                }
                composer.selecting = true;
                ui.last_edit = ui.time;
            }
        }
        if composer.selecting {
            if ui.down && ui.clicks < 2 {
                composer.editor.set_cursor(hit(ui), true);
            } else if !ui.down {
                composer.selecting = false;
            }
        }

        let focus = ui.anim(id("composer-focus"), f32::from(u8::from(typing)));
        let raised = Rect::new(card.x + 8.0, card.y + 10.0, card.w - 16.0, card.h);
        p.shadow_under(raised, fade(t.shadow, 0.8), theme::RADIUS_LG, 28.0, (card, theme::RADIUS_LG, t.surface));
        // While the agent works, its light falls from behind the box.
        let glow = ui.spring(id("composer-glow"), f32::from(u8::from(works)));
        if glow > 0.0 {
            let behind = Rect::new(card.x + 14.0, card.y + 10.0, card.w - 28.0, card.h - 20.0);
            p.shadow(behind, fade(color, glow * if t.is_light() { 0.32 } else { 0.17 }), 30.0, 44.0);
        }
        let edge = mix(t.border, t.border_strong, 0.4 + 0.6 * focus);
        let lit = mix(edge, t.text, if t.is_light() { 0.02 } else { 0.10 });
        p.raised(card, t.surface, theme::RADIUS_LG, (lit, edge));

        let clip = p.push_clip(Rect::new(text_area.x - 2.0, text_area.y, text_area.w + 4.0, text_area.h));
        let selection = self.composer.editor.selection();
        if !selection.is_empty() && preedit.is_none() {
            for (x0, x1, y) in layout.selection_spans(selection.start, selection.end, false) {
                p.rect(Rect::new(origin.0 + x0, origin.1 + y, x1 - x0, line_h), t.selection, 2.0);
            }
        }
        if speaking && shown.is_empty() {
            p.label("Listening", theme::BODY, origin.0, origin.1, t.text_faint);
        } else if let Some(guess) = guess.as_deref().filter(|_| shown.is_empty()) {
            draw_suggestion(p, ui, guess, (origin.0, origin.1, text_w), line_h);
        } else if shown.is_empty() {
            // While an approval waits, what is written here is the reason of a no (an MCP server's takes none).
            let first = if elsewhere { None } else { self.facing_ask() };
            let approving = first.is_some_and(|(_, ask)| ask.from.is_empty());
            let invite = match self.lead_invites().filter(|_| !elsewhere) {
                _ if approving => format!("Message {}, or write why you deny this", agent.name),
                Some(invite) => invite.to_owned(),
                None => format!("Message {}", agent.name),
            };
            p.label(&invite, theme::BODY, origin.0, origin.1, t.text_faint);
        } else if changing.is_some() {
            p.rich(&layout, origin.0, origin.1, &[t.text, t.text_faint], t.code_bg);
        } else {
            p.text(&layout, origin.0, origin.1, t.text);
        }
        // The input method's text is underlined until committed.
        if let Some(range) = preedit.as_ref().filter(|_| live.is_none()) {
            for (x0, x1, y) in layout.selection_spans(range.start, range.end, false) {
                p.rect(Rect::new(origin.0 + x0, origin.1 + y + line_h - 5.0, x1 - x0, 1.5), t.mark, 0.0);
            }
        }
        if ui.caret_visible() && (selection.is_empty() || preedit.is_some()) && typing {
            p.rect(Rect::new(origin.0 + caret_x - 1.0, origin.1 + caret_y + 3.0, 2.0, line_h - 6.0), t.mark, 0.0);
        }
        p.set_clip(clip);
        let content_h = layout.height();
        self.composer.scroll.bar(p, ui, bar_area, content_h);
        self.composer.layout = if preedit.is_none() { Some((layout, origin)) } else { None };

        // Under the text: files to send along at the left, what the agent thinks with at the right, and
        // between that and the arrow the microphone. While the user speaks, the row is about that instead.
        let item_y = card.bottom() - 9.0 - 30.0;
        if speaking {
            self.draw_listening(p, ui, (card, item_y), actions);
        } else {
            self.draw_tools(p, ui, (card, item_y), agent, actions);
        }

        // A session a usage limit stopped says when it goes on, right on top of the composer; what was sent while
        // the agent works waits above that, and a waiting approval on top of it all.
        let resuming = self.draw_resume(p, ui, (x, card.y - 8.0, width), actions);
        let led = self.draw_lead_tray(p, ui, (x, resuming, width), actions);
        let waiting = self.draw_queue(p, ui, (x, led, width), actions);
        let top = if waiting < card.y - 8.0 { waiting } else { card.y };
        let over = (x, waiting - 2.0, width);
        let drawn = match self.facing() {
            // A question is answered on a card of its own.
            Some(Facing::Ask { session, ask, passed }) if self.asks_question(&session, &ask) => {
                let Some(mut form) = self.question.take() else { return top };
                // An MCP server's question is the server's, with its own words over it; one of a session the
                // lead left to the user is that session's, with the lead's.
                let who = match &passed {
                    Some((title, said)) => (title.as_str(), said.as_str()),
                    None if ask.from.is_empty() => (agent.name.as_str(), ""),
                    None => (ask.from.as_str(), ask.reason.as_str()),
                };
                let drawn = form.draw(p, ui, over, &ask.input, who);
                // A link in the question's words goes where one in a reply does.
                if let Some(link) = drawn.link
                    && let Some(thread) = self.thread_mut()
                {
                    thread.open_link(link, actions);
                }
                if drawn.goes {
                    self.spoken_out(true, actions);
                } else if drawn.unsays {
                    self.say_nothing(actions);
                }
                match drawn.verdict {
                    Some(verdict) => self.decide(verdict, actions),
                    None => self.question = Some(form),
                }
                drawn.top
            }
            Some(Facing::Ask { ask, passed, .. }) => {
                let who = match &passed {
                    Some((title, said)) => (title.as_str(), said.as_str()),
                    None => (agent.name.as_str(), ""),
                };
                self.draw_ask(p, ui, over, &ask, who, actions)
            }
            Some(Facing::Access(asked)) => self.draw_access(p, ui, over, &asked, actions),
            Some(Facing::Start(new)) => self.draw_starts(p, ui, over, &new, actions),
            None => top,
        };
        // The conversation makes room for what comes over the box, and takes it back, in one movement.
        let page = id(("over-the-box", self.current.as_deref()));
        card.y - ui.glide(page, card.y - drawn)
    }

    /// What stands under the text of the message box `card`, in the row whose top is `item_y`: files to
    /// send along at the left, what the agent thinks with at the right, the microphone, and the arrow that
    /// sends (or the square that stops).
    fn draw_tools(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (card, item_y): (Rect, f32),
        agent: &Agent,
        actions: &mut Vec<Action>,
    ) {
        let t = p.theme;
        // The arrow's disc stands as far from the side as from the bottom, and the microphone midway between
        // what is drawn at either side of it: that disc, and the model's chevron, which ends 9 inside its
        // button.
        let send = Rect::new(card.right() - 9.0 - 30.0, item_y, 30.0, 30.0);
        let microphone = Rect::new(send.x - 9.0 - 30.0, item_y, 30.0, 30.0);
        let mut room = microphone.x - 8.0;
        if let Some(connection) = self.connection(agent) {
            let label = self.thinks_with(&connection, agent);
            let width = 58.0 + p.layout(&label, theme::SMALL, None).width().min(220.0);
            // The model wears its provider's mark.
            let at = (microphone.x - width, item_y);
            let model = self.toolbar_button(p, ui, at, (None, &label, 220.0), Menu::Model);
            self.provider_mark(p, &connection, (model.x + 17.0, model.y + 15.0), 15.0, t.text_muted);
            room = model.x - 8.0;
        }
        self.draw_microphone(p, ui, microphone, actions);
        if icon_button(p, ui, Rect::new(card.x + 8.0, item_y, 30.0, 30.0), icon::PAPERCLIP, true) {
            actions.push(Action::PickFiles);
        }
        self.draw_attached(p, ui, (card.x + 44.0, item_y, room));

        // Send, or stop while the agent works, or the subagents it sent once its own turn is over. What is
        // written while it works waits for its next step.
        let ready = !self.composer.editor.text().trim().is_empty() || !self.composer.files.is_empty();
        let busy = self.thread().is_some_and(Thread::works) && !ready;
        let hovered = ui.hovered(send) && (busy || ready);
        let hover = ui.anim(id("send"), f32::from(u8::from(hovered)));
        let center = (send.x + 15.0, send.y + 15.0);
        if busy {
            p.rect(send, mix(t.hover, t.active, hover), 15.0);
            p.rect(Rect::new(send.x + 10.0, send.y + 10.0, 10.0, 10.0), t.text, 2.5);
        } else if ready {
            p.pressable(send, t.accent, 15.0, hover);
            icon::draw(p, icon::ARROW_UP, center, 18.0, t.on_accent);
        } else {
            p.rect(send, t.hover, 15.0);
            icon::draw(p, icon::ARROW_UP, center, 18.0, t.text_faint);
        }
        if busy && self.stops_here() {
            // It was asked to stop and has not: what the button does now is more than it did.
            ui.tip(id("stop-here"), send, || crate::tip::Tip::text("Stop now, with all it runs"));
        }
        if busy && let Some(thread) = self.thread().filter(|thread| !thread.busy) {
            ui.tip(id("stop-helpers"), send, || {
                crate::tip::Tip::text(match thread.helpers().len() {
                    1 => "Stop its subagent".to_owned(),
                    all => format!("Stop its {all} subagents"),
                })
            });
        }
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(send) {
                if busy {
                    self.stop_what_works(actions);
                } else {
                    let (text, files) = self.take_draft();
                    self.send(&text, false, files, actions);
                }
            }
        }
    }

    /// The files that go with the message, as pills from `x` to at most
    /// `right`: a click takes one off again.
    fn draw_attached(&mut self, p: &mut Painter, ui: &mut Ui, (mut x, y, right): (f32, f32, f32)) {
        let t = p.theme;
        let mut remove = None;
        for (index, file) in self.composer.files.iter().enumerate() {
            let mut name = p.layout(folder_name(file), theme::TINY, None);
            name.truncate(p.fonts, 130.0);
            // A picture shows itself, small, before its name.
            let picture = media_type(file).is_some();
            let lead = if picture { 22.0 } else { 0.0 };
            let pill = Rect::new(x, y + 3.0, name.width() + 34.0 + lead, 24.0);
            if pill.right() > right {
                // No room for the rest: how many more there are.
                let more = format!("+{}", self.composer.files.len() - index);
                p.label(&more, theme::TINY, x + 2.0, y + 8.0, t.text_faint);
                break;
            }
            let hovered = ui.hovered(pill);
            p.bordered(pill, if hovered { t.hover } else { t.bg }, 12.0, 1.0, t.border_strong);
            if picture {
                p.image(file, Rect::new(pill.x + 4.0, pill.y + 3.0, 18.0, 18.0), 6.0);
            }
            p.text(&name, pill.x + 10.0 + lead, pill.y + (pill.h - name.height()) * 0.5, t.text_muted);
            let cross = if hovered { t.text } else { t.text_faint };
            icon::draw(p, icon::X, (pill.right() - 13.0, pill.y + 12.0), 11.0, cross);
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(pill) {
                    remove = Some(index);
                }
            }
            x = pill.right() + 6.0;
        }
        if let Some(index) = remove {
            self.composer.files.remove(index);
        }
    }

    /// Files were picked to go with the message (none when the picker was cancelled).
    pub fn files_picked(&mut self, files: Vec<String>) {
        self.show_draft();
        for file in files {
            if !self.composer.files.contains(&file) {
                self.composer.files.push(file);
            }
        }
    }

    /// The up or down arrow in the message box: goes through what the
    /// user sent in the open session before ([`Composer::recall`]). Returns
    /// whether the key was taken.
    pub(super) fn recall(&mut self, older: bool) -> bool {
        let Some(thread) = self.current.as_deref().and_then(|id| self.threads.get(id)) else { return false };
        let mut sent: Vec<&str> = Vec::new();
        for entry in thread.session.entries.iter().rev() {
            if let atroxabot_core::Entry::User { text, by: atroxabot_core::Sender::User, .. } = entry
                && !text.trim().is_empty()
                && sent.last() != Some(&text.as_str())
            {
                sent.push(text);
                if sent.len() == RECALLED {
                    break;
                }
            }
        }
        self.composer.recall(older, &sent)
    }

    /// Takes what was written and the files that go with it.
    pub(super) fn take_draft(&mut self) -> (String, Vec<String>) {
        (self.composer.editor.take(), std::mem::take(&mut self.composer.files))
    }

    /// Whether `ask`, of `session`, is a question of the agent's (not an
    /// approval), with a form ready for its answers.
    pub(super) fn asks_question(&mut self, session: &str, ask: &Ask) -> bool {
        if ask.tool != question::TOOL {
            return false;
        }
        if self.question.as_ref().is_none_or(|form| !form.is_of(session, &ask.id)) {
            // The files a question names are found from the folder its session works in.
            let folder = self.threads.get(session).map(|thread| thread.session.folder()).unwrap_or_default();
            self.question = QuestionForm::new(ask, &folder).map(|form| form.asked_in(session));
        }
        self.question.is_some()
    }

    /// Whether a question of the agent's is waiting on the open session.
    pub(super) fn answering(&self) -> bool {
        let facing = |form: &QuestionForm| self.facing_ask().is_some_and(|(of, ask)| form.is_of(&of, &ask.id));
        self.question.as_ref().is_some_and(facing)
    }

    /// The commands and skills a message to the agent in use can start with, each a name and a
    /// line on it: the app's own, then what the session's process offers (its folder's too), or
    /// else the account, and the library's skills where the list does not have them yet.
    fn commands_on_offer(&self) -> Vec<(String, String)> {
        let line = |text: &str| -> String { text.lines().next().unwrap_or_default().chars().take(160).collect() };
        let mut commands = vec![("clear".to_owned(), "Empty this session and start with a fresh context".to_owned())];
        let Some(connection) = self.agent_in_use().and_then(|agent| self.connection(&agent)) else { return commands };
        if connection.kind != ConnectionKind::Codex && !connection.kind.is_acp() {
            commands.push(("compact".to_owned(), "Summarise the conversation to free up its context".to_owned()));
        }
        let said = self.thread().and_then(|thread| thread.commands.clone());
        let listed: Vec<(String, String)> = match (said, connection.kind) {
            (Some(listed), kind) if kind == ConnectionKind::ClaudeAgent || kind.is_acp() => listed,
            (None, ConnectionKind::ClaudeAgent) => match self.claude.get(&connection.id) {
                Some(Account::Ready(info)) => {
                    info.commands.iter().map(|command| (command.name.clone(), line(&command.description))).collect()
                }
                _ => Vec::new(),
            },
            (None, kind) if kind.is_acp() => match self.acp.get(&connection.id) {
                Some(AcpAccount::Ready(info)) => {
                    info.commands.iter().map(|command| (command.name.clone(), line(&command.description))).collect()
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        for (name, about) in listed {
            if !commands.iter().any(|(known, _)| *known == name) {
                commands.push((name, about));
            }
        }
        // The library's skills: an API agent loads one with its tool, and a Claude account gets
        // them as a plugin, which its process lists only once it runs (`library:<name>`).
        if !connection.kind.is_account() || connection.kind == ConnectionKind::ClaudeAgent {
            for skill in &self.skills.installed {
                if !commands.iter().any(|(known, _)| short_name(known) == skill.name) {
                    commands.push((skill.name.clone(), line(&skill.description)));
                }
            }
        }
        commands
    }

    /// The commands and skills the message being written could start with:
    /// their names and a line on each, the closest first ([`slash_rank`]).
    /// Empty unless the message is a slash and (so far) one word.
    pub(super) fn slash_matches(&self) -> Vec<(String, String)> {
        let typed = self.composer.editor.text();
        let Some(needle) = typed.strip_prefix('/').filter(|rest| !rest.contains(char::is_whitespace)) else {
            return Vec::new();
        };
        if self.composer.slash_off {
            return Vec::new();
        }
        let needle = needle.to_lowercase();
        let mut found: Vec<(u8, (String, String))> = self
            .commands_on_offer()
            .into_iter()
            .filter_map(|command| Some((slash_rank(&command.0, &needle)?, command)))
            .collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.truncate(60);
        found.into_iter().map(|(_, command)| command).collect()
    }

    /// `text` as it is sent: a message that starts with a skill's name without the plugin it is
    /// of names it in full ([`full_name`]).
    pub(super) fn full_command(&self, text: &str) -> Option<String> {
        full_name(&self.commands_on_offer(), text)
    }

    /// A key while the list of commands is up: arrows move, Tab or Enter
    /// takes the picked one, Esc puts the list away. Returns whether the
    /// key was the list's.
    pub(super) fn slash_key(&mut self, event: &KeyEvent) -> bool {
        let typed = self.composer.editor.text().to_owned();
        if !typed.starts_with('/') {
            self.composer.slash_off = false;
        }
        let found = self.slash_matches();
        if found.is_empty() {
            return false;
        }
        let picked = self.composer.slash.min(found.len() - 1);
        match &event.logical_key {
            Key::Named(NamedKey::ArrowUp) => self.composer.slash = picked.saturating_sub(1),
            Key::Named(NamedKey::ArrowDown) => self.composer.slash = (picked + 1).min(found.len() - 1),
            Key::Named(NamedKey::Escape) => self.composer.slash_off = true,
            // The command already written out in full is sent as it is.
            Key::Named(NamedKey::Enter) if typed[1..] == found[picked].0 => return false,
            Key::Named(NamedKey::Enter | NamedKey::Tab) => self.take_command(&found[picked].0),
            _ => {
                self.composer.slash = 0;
                return false;
            }
        }
        true
    }

    /// Writes the command `name` into the message box, ready for what it takes.
    fn take_command(&mut self, name: &str) {
        self.composer.editor.take();
        self.composer.editor.insert(&format!("/{name} "));
        self.composer.slash = 0;
    }

    /// The `@` word being written at the caret: where it starts and what follows the `@`.
    fn mention(&self) -> Option<(usize, &str)> {
        let editor = &self.composer.editor;
        mention_at(editor.text(), editor.cursor()).filter(|_| editor.selection().is_empty())
    }

    /// The message changed: the files of the session's folder are listed
    /// once for each `@` word (anew each time, as files come and go). A word
    /// that leaves the folder (`../`) lists the folder it reaches instead, one
    /// level at a time.
    pub(super) fn mention_typed(&mut self, actions: &mut Vec<Action>) {
        if self.on_lead() {
            // It has no folder: there the word names a session, which are known already.
            if self.mention().is_none() {
                self.composer.mention_off = false;
            }
            return;
        }
        let folder = self.work_folder();
        let Some((start, up)) =
            self.mention().map(|(start, needle)| (start, outside(needle).map(|(dir, _)| dir.to_owned())))
        else {
            (self.composer.mention_off, self.composer.listed_at) = (false, None);
            return;
        };
        let (place, action) = match up {
            Some(dir) => {
                let place = std::path::Path::new(&folder).join(dir).display().to_string();
                (place.clone(), Action::ListEntries(place))
            }
            None => (folder.clone(), Action::ListFiles(folder)),
        };
        let elsewhere = self.composer.listing.0 != place;
        if elsewhere {
            self.composer.listing = (place, Vec::new());
        }
        if elsewhere || self.composer.listed_at != Some(start) {
            self.composer.listed_at = Some(start);
            actions.push(action);
        }
    }

    /// The files of `folder` were listed.
    pub fn files_listed(&mut self, folder: &str, files: Vec<String>) {
        if folder == self.composer.listing.0 {
            let searchable = |path: String| {
                let lower = path.to_lowercase();
                (path, lower)
            };
            self.composer.listing.1 = files.into_iter().map(searchable).collect();
        }
    }

    /// The files the `@` word being written could name: those whose name
    /// starts with it, then those whose name holds it, then those whose
    /// path does. Past `../`, what is in the folder reached, folders ending
    /// in `/` and hidden ones only once a `.` is typed. Empty when no such
    /// word is being written.
    fn mention_matches(&self) -> Vec<String> {
        let Some((_, needle)) = self.mention().filter(|_| !self.composer.mention_off) else { return Vec::new() };
        if self.on_lead() {
            return self.sessions_named(needle).into_iter().map(|known| known.title.clone()).collect();
        }
        let (dir, needle) = outside(needle).map_or((None, needle), |(dir, name)| (Some(dir), name));
        let hidden = dir.is_none() || needle.starts_with('.');
        let needle = needle.to_lowercase();
        let mut found: Vec<_> = self
            .composer
            .listing
            .1
            .iter()
            .filter(|(path, lower)| lower.contains(&needle) && (hidden || !path.starts_with('.')))
            .collect();
        found.sort_by_cached_key(|(path, lower)| {
            let name = lower.trim_end_matches('/').rsplit('/').next().unwrap_or(lower);
            (!name.starts_with(&needle), !name.contains(&needle), path.len())
        });
        let written = |path: &String| dir.map_or_else(|| path.clone(), |dir| format!("{dir}/{path}"));
        found.into_iter().take(60).map(|(path, _)| written(path)).collect()
    }

    /// A key while the list of files is up: arrows move, Tab or Enter takes
    /// the picked one, Esc puts the list away. Returns whether the key was
    /// the list's.
    pub(super) fn mention_key(&mut self, event: &KeyEvent) -> bool {
        let found = self.mention_matches();
        if found.is_empty() {
            return false;
        }
        let picked = self.composer.mention.min(found.len() - 1);
        match &event.logical_key {
            Key::Named(NamedKey::ArrowUp) => self.composer.mention = picked.saturating_sub(1),
            Key::Named(NamedKey::ArrowDown) => self.composer.mention = (picked + 1).min(found.len() - 1),
            Key::Named(NamedKey::Escape) => self.composer.mention_off = true,
            Key::Named(NamedKey::Enter | NamedKey::Tab) => self.take_mention(&found[picked]),
            _ => {
                self.composer.mention = 0;
                return false;
            }
        }
        true
    }

    /// The agent's sessions whose title holds `needle`, the last changed first: what an `@` word names in a
    /// message to the lead.
    fn sessions_named(&self, needle: &str) -> Vec<&atroxabot_core::SessionSummary> {
        let needle = needle.trim_start_matches('"').to_lowercase();
        let mut known: Vec<_> = self
            .sessions
            .iter()
            .filter(|known| !known.lead && Some(known.agent.as_str()) == self.agent.as_deref())
            .filter(|known| !known.title.is_empty() && known.title.to_lowercase().contains(&needle))
            .collect();
        known.sort_by_key(|known| std::cmp::Reverse(known.updated));
        known.truncate(60);
        known
    }

    /// Writes the file `path` where the `@` word is, in quotes when it holds
    /// a space. A folder (`…/`) is written open, so the list goes on into it.
    fn take_mention(&mut self, path: &str) {
        let Some((start, _)) = self.mention() else { return };
        let editor = &mut self.composer.editor;
        let end = editor.cursor();
        editor.set_cursor(start, false);
        editor.set_cursor(end, true);
        editor.insert(&if path.contains(char::is_whitespace) {
            format!("@\"{path}\" ")
        } else if path.ends_with('/') {
            format!("@{path}")
        } else {
            format!("@{path} ")
        });
        self.composer.mention = 0;
    }

    /// The list of commands and skills, over the message box, while a slash
    /// is being typed, or of files while an `@` word is.
    pub(super) fn draw_slash(&mut self, p: &mut Painter, ui: &mut Ui, actions: &mut Vec<Action>) {
        if self.modal.is_some() {
            return;
        }
        let commands = self.slash_matches();
        if !commands.is_empty() {
            let slash =
                |p: &mut Painter, _: usize, at: (f32, f32)| icon::draw(p, icon::SLASH, at, 14.0, p.theme.text_muted);
            if let Some(index) = self.draw_list(p, ui, &commands, self.composer.slash, &slash) {
                self.take_command(&commands[index].0);
            }
            return;
        }
        // A file's name, then faintly where it is; a folder's keeps its `/`.
        let files = self.mention_matches();
        if self.on_lead() {
            // A session's title and how it stands, by the mark of what it runs on.
            let known = match self.mention() {
                Some((_, needle)) if !files.is_empty() => self.sessions_named(needle),
                _ => return,
            };
            let sessions: Vec<_> = known.iter().filter_map(|known| self.worker(&known.id, &[])).collect();
            let rows: Vec<_> = sessions.iter().map(|one| (one.title.clone(), one.words.clone())).collect();
            let mark = |p: &mut Painter, index: usize, at: (f32, f32)| {
                let ink = p.theme.text_muted;
                match sessions.get(index).and_then(|one| one.provider.as_ref()) {
                    Some(provider) => self.provider_mark(p, provider, at, 15.0, ink),
                    None => icon::draw(p, icon::MESSAGE, at, 14.0, ink),
                }
            };
            if let Some(index) = self.draw_list(p, ui, &rows, self.composer.mention, &mark) {
                self.take_mention(&files[index]);
            }
            return;
        }
        let rows: Vec<_> = files
            .iter()
            .map(|path| {
                let slash = if path.ends_with('/') { "/" } else { "" };
                let path = path.trim_end_matches('/');
                path.rsplit_once('/').map_or((format!("{path}{slash}"), String::new()), |(dir, name)| {
                    (format!("{name}{slash}"), dir.into())
                })
            })
            .collect();
        let mark = |p: &mut Painter, index: usize, at: (f32, f32)| {
            let glyph = if files[index].ends_with('/') { icon::FOLDER } else { icon::FILE };
            icon::draw(p, glyph, at, 14.0, p.theme.text_muted);
        };
        if !rows.is_empty()
            && let Some(index) = self.draw_list(p, ui, &rows, self.composer.mention, &mark)
        {
            self.take_mention(&files[index]);
            self.mention_typed(actions);
        }
    }

    /// A list over the message box: each row a name and a line on it, the
    /// `picked` one lit, with what `mark` draws for it at a place before
    /// them. Returns the row that was clicked.
    fn draw_list(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        found: &[(String, String)],
        picked: usize,
        mark: RowMark,
    ) -> Option<usize> {
        let t = p.theme;
        let picked = picked.min(found.len().saturating_sub(1));
        // The picked row stays in view: the window of rows moves with it.
        let first = picked.saturating_sub(SHOWN - 1).min(found.len().saturating_sub(SHOWN));
        let rows = found.len().min(SHOWN);
        let card = self.composer.card;
        let list =
            Rect::new(card.x, card.y - 10.0 - (rows as f32 * ROW + 12.0), card.w.min(600.0), rows as f32 * ROW + 12.0);
        p.shadow(Rect::new(list.x, list.y + 8.0, list.w, list.h), t.shadow, theme::RADIUS, 24.0);
        p.bordered(list, t.surface, theme::RADIUS, 1.0, t.border_strong);
        let mut take = None;
        for (index, (name, about)) in found.iter().enumerate().skip(first).take(SHOWN) {
            let row = Rect::new(list.x + 6.0, list.y + 6.0 + (index - first) as f32 * ROW, list.w - 12.0, ROW - 2.0);
            let hovered = row.contains(ui.mouse);
            if index == picked || hovered {
                p.rect(row, if index == picked { t.hover } else { fade(t.hover, 0.5) }, theme::RADIUS_SM);
            }
            let mid = row.y + row.h * 0.5;
            mark(p, index, (row.x + 18.0, mid));
            let mut command = p.layout(name, theme::LABEL, None);
            command.truncate(p.fonts, row.w * 0.5);
            p.text(&command, row.x + 34.0, mid - command.height() * 0.5, t.text);
            let mut line = p.layout(about, theme::TINY, None);
            line.truncate(p.fonts, row.w - command.width() - 62.0);
            p.text(&line, row.x + 46.0 + command.width(), mid - line.height() * 0.5 + 0.5, t.text_faint);
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.released && row.contains(ui.press_pos) {
                    take = Some(index);
                }
            }
        }
        take
    }

    /// A ghost button at `(x, y)` with an icon (or room for a mark the
    /// caller draws), a label and a chevron, that toggles `menu`. Returns
    /// its rect.
    pub(super) fn toolbar_button(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y): (f32, f32),
        (glyph, label, widest): (Option<char>, &str, f32),
        menu: Menu,
    ) -> Rect {
        let t = p.theme;
        let mut text = p.layout(label, theme::SMALL, None);
        text.truncate(p.fonts, widest);
        let rect = Rect::new(x, y, 32.0 + text.width() + 26.0, 30.0);
        let open = self.menu_open(menu);
        let hovered = ui.hovered(rect);
        let hover = ui.anim(id(("toolbar", menu)), f32::from(u8::from(hovered || open)));
        p.rect(rect, fade(t.hover, hover), theme::RADIUS_SM);
        let color = mix(t.text_muted, t.text, hover);
        let mid = y + 15.0;
        if let Some(glyph) = glyph {
            icon::draw(p, glyph, (rect.x + 17.0, mid), 15.0, color);
        }
        p.text(&text, rect.x + 32.0, mid - text.height() * 0.5, color);
        icon::draw(p, icon::CHEVRON_DOWN, (rect.right() - 14.0, mid), 13.0, fade(color, 0.7));
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(rect) {
                self.toggle_menu(menu, rect);
            }
        }
        rect
    }

    /// The approval card ending at `bottom`: what the agent (or the session a
    /// lead brings it from, with what the lead said) wants to do and the
    /// three answers. Returns its top edge.
    fn draw_ask(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, bottom, width): (f32, f32, f32),
        ask: &Ask,
        (agent, said): (&str, &str),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        // The lead's words go between who asks and what for, in as many lines as they take, up to four.
        let said = p.layout(said.trim(), theme::SMALL, Some(width - 60.0));
        let said_h = if said.width() > 0.0 { said.height().min(4.0 * said.line_height()).ceil() + 8.0 } else { 0.0 };
        let about = if ask.summary.is_empty() { ask.input.as_str() } else { ask.summary.as_str() };
        let about = p.layout(about, Style::mono(12.5), Some(width - 62.0));
        let about_h = about.height().min(4.0 * about.line_height());
        let under = if ask.reason.is_empty() || ask.reason == ask.summary { 46.0 } else { 58.0 };
        let tall = under + said_h + about_h + 58.0;
        let card = Rect::new(x, bottom - tall, width, tall);
        let since = p.here();
        asking(p, card);
        // What an MCP server asks for is its own: a page to open, or a go-ahead.
        let server = !ask.from.is_empty();
        let mark = if !ask.link.is_empty() {
            icon::LINK
        } else if server {
            icon::PLUG
        } else {
            icon::SHIELD
        };
        icon::draw(p, mark, (card.x + 24.0, card.y + 25.0), 16.0, t.text);
        let title = match (server, ask.link.is_empty()) {
            (true, false) => format!("{} asks you to open a page", ask.from),
            (true, true) => format!("{} asks for your go-ahead", ask.from),
            (false, _) => format!("{agent} wants to use {}", ask.tool),
        };
        p.label(&title, theme::LABEL, card.x + 42.0, card.y + 16.0, t.text);
        if !ask.reason.is_empty() && ask.reason != ask.summary {
            let mut reason = p.layout(&ask.reason, theme::TINY, None);
            reason.truncate(p.fonts, width - 64.0);
            p.text(&reason, card.x + 42.0, card.y + 35.0, t.text_faint);
        }
        if said_h > 0.0 {
            // Without a reason of the engine's over them, they stand right under the title.
            let up = if ask.reason.is_empty() || ask.reason == ask.summary { 12.0 } else { 0.0 };
            let clip = p.push_clip(Rect::new(card.x, card.y + 52.0 - up, width, said_h - 4.0));
            p.text(&said, card.x + 42.0, card.y + 52.0 - up, t.text_muted);
            p.set_clip(clip);
        }
        // What it wants to do stands in line with the title. Where nothing stands between them, it comes up.
        let up = if ask.reason.is_empty() || ask.reason == ask.summary { 12.0 } else { 0.0 };
        let at = (card.x + 42.0, card.y + 58.0 - up + said_h);
        let clip = p.push_clip(Rect::new(at.0, at.1, width - 58.0, about_h));
        p.text(&about, at.0, at.1, t.text);
        p.set_clip(clip);

        let y = card.bottom() - 42.0;
        let mut right = card.right() - 16.0;
        let mut verdict = None;
        // "Always allow" only where it can stop the asking; elsewhere it would be a second "Allow".
        // What it covers is said where that is more than this very call.
        let label =
            if ask.scope.is_empty() { "Always allow".to_owned() } else { format!("Always allow {}", ask.scope) };
        let wide = p.layout(&label, theme::LABEL, None).width() + 32.0;
        let always =
            ask.always.then_some((label.as_str(), wide.max(112.0), ButtonStyle::Secondary, Verdict::AllowAlways));
        let yes = if ask.link.is_empty() { ("Allow  ↵", 92.0) } else { ("Open  ↵", 92.0) };
        for (label, w, style, answer) in
            std::iter::once((yes.0, yes.1, ButtonStyle::Primary, Verdict::Allow)).chain(always)
        {
            right -= w;
            if button(p, ui, Rect::new(right, y, w, 30.0), label, style, true) {
                verdict = Some(answer);
            }
            right -= 8.0;
        }
        // What is written in the message box goes with a no, as the reason (a server takes none).
        let (label, wide) = if server {
            ("Decline  esc", 104.0)
        } else if self.reason().is_empty() {
            ("Deny  esc", 92.0)
        } else {
            ("Deny with reason  esc", 164.0)
        };
        if button(p, ui, Rect::new(right - wide, y, wide, 30.0), label, ButtonStyle::Ghost, true) {
            self.deny(actions);
        }
        if let Some(verdict) = verdict {
            self.decide(verdict, actions);
        }
        come_up(p, ui, since, id(("ask", &ask.id)));
        card.y - 6.0
    }

    /// What is written in the message box while an approval waits: why the
    /// user says no to it, if they do.
    fn reason(&self) -> &str {
        self.composer.editor.text().trim()
    }

    /// Says no to the waiting approval. What is written in the message box
    /// goes to the agent as the reason, so it knows what to do instead, and
    /// is taken out of the box. Codex, Antigravity and Grok take no reason with a
    /// no: there it is sent as a message, which the agent reads at its next step.
    pub(super) fn deny(&mut self, actions: &mut Vec<Action>) {
        let Some((session, asked)) = self.facing_ask() else { return };
        // An MCP server is only told no: what is written stays for the agent.
        if !asked.from.is_empty() {
            self.decide(Verdict::Deny(String::new()), actions);
            return;
        }
        let why = self.reason().to_owned();
        let wordless = self.wordless(&session);
        if why.is_empty() || !wordless {
            if !why.is_empty() {
                self.composer.editor.take();
            }
            self.decide(Verdict::Deny(why), actions);
        } else {
            self.decide(Verdict::Deny(String::new()), actions);
            let (text, files) = self.take_draft();
            if self.current.as_deref() == Some(session.as_str()) {
                self.send(&text, false, files, actions);
            } else {
                // Answered on the lead's page: the words are for the session that asked.
                self.follow_up(&session, &text, files, actions);
            }
        }
    }
}

/// `text` with the command it starts with named in full: `/cleanup now` is `/fstack-extras:cleanup
/// now` when `cleanup` is no command of its own among `commands` and only one plugin's skill there
/// is called that. `None` when the text is to be sent as it is.
fn full_name(commands: &[(String, String)], text: &str) -> Option<String> {
    let rest = text.strip_prefix('/')?;
    let name = rest.split_whitespace().next().filter(|name| rest.starts_with(name))?;
    if commands.iter().any(|(known, _)| known == name) {
        return None;
    }
    let mut named = commands.iter().filter(|(known, _)| known.contains(':') && short_name(known) == name);
    let (full, _) = named.next().filter(|_| named.next().is_none())?;
    Some(format!("/{full}{}", &rest[name.len()..]))
}

/// How close the command `name` is to the lower-case letters typed after a slash, the closest
/// lowest: it is them (with or without the plugin it is of), starts with them, is a plugin's
/// whose own name starts with them, or only holds them. `None` when it does not hold them.
fn slash_rank(name: &str, needle: &str) -> Option<u8> {
    let name = name.to_lowercase();
    let short = short_name(&name);
    if name == needle || short == needle {
        Some(0)
    } else if name.starts_with(needle) {
        Some(1)
    } else if short.starts_with(needle) {
        Some(2)
    } else {
        name.contains(needle).then_some(3)
    }
}

/// An `@` word that leaves the session's folder (`..`, `../`, `../../web/sr`):
/// the folder it reaches, written as typed without its last `/`, and the
/// start of a name typed after it.
fn outside(needle: &str) -> Option<(&str, &str)> {
    if needle == ".." {
        return Some(("..", ""));
    }
    if needle.starts_with("../") { needle.rsplit_once('/') } else { None }
}

/// The `@` word that ends at `cursor` in `text`, if one is being written
/// there: where its `@` is and what follows it. An `@` only opens one at
/// the start of the text or after a space, so an email address is left alone.
fn mention_at(text: &str, cursor: usize) -> Option<(usize, &str)> {
    let before = text.get(..cursor)?;
    let start = before.rfind('@')?;
    let needle = &before[start + 1..];
    let opens = before[..start].chars().next_back().is_none_or(char::is_whitespace);
    (opens && !needle.contains(char::is_whitespace)).then_some((start, needle))
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{Agent, Config};

    use super::super::tests::{paint, signed_in};
    use super::*;

    #[test]
    fn what_is_dictated_goes_on_with_the_sentence_that_stands_there() {
        let (mut composer, how) = (Composer::default(), Speech::default());
        composer.dictated("", "We went home", &how);
        composer.dictated("", "And then we slept.", &how);
        assert_eq!(composer.editor.text(), "We went home and then we slept.");
        composer.dictated("", "It was late.\n", &how);
        composer.dictated("", "I think.", &how);
        assert_eq!(composer.editor.text(), "We went home and then we slept. It was late.\nI think.");
        // Before words that stand there already, it is set apart from them too.
        composer.editor.set_cursor("We went".len(), false);
        composer.dictated("", "All", &how);
        assert_eq!(composer.before_the_caret(), "We went all");
        assert!(composer.editor.text().starts_with("We went all home and"));
    }

    #[test]
    fn a_skill_is_found_and_sent_by_its_own_name() {
        let commands: Vec<(String, String)> =
            ["clear", "fstack-extras:cleanup", "fstack:writing-code", "design:review", "ngd:review", "pdf"]
                .iter()
                .map(|name| ((*name).to_owned(), String::new()))
                .collect();
        assert_eq!(short_name("fstack-extras:cleanup"), "cleanup");
        assert_eq!(short_name("pdf"), "pdf");
        // The closest first: the name itself, what starts with it, a plugin's skill that does.
        assert_eq!(slash_rank("fstack-extras:cleanup", "cleanup"), Some(0));
        assert_eq!(slash_rank("clear", "cl"), Some(1));
        assert_eq!(slash_rank("fstack-extras:cleanup", "cl"), Some(2));
        assert_eq!(slash_rank("fstack-extras:cleanup", "extras"), Some(3));
        assert_eq!(slash_rank("Fstack:Writing-Code", "writing"), Some(2));
        assert_eq!(slash_rank("pdf", "cleanup"), None);
        // Sent without its plugin, a skill is named in full, with what was written after it.
        assert_eq!(full_name(&commands, "/cleanup"), Some("/fstack-extras:cleanup".to_owned()));
        assert_eq!(
            full_name(&commands, "/cleanup the parser\nand tests"),
            Some("/fstack-extras:cleanup the parser\nand tests".to_owned())
        );
        // A command of its own, a name two plugins have, and anything else are sent as written.
        for text in ["/clear", "/pdf notes", "/review", "/nothing", "/ cleanup", "cleanup", "/", ""] {
            assert_eq!(full_name(&commands, text), None, "{text:?}");
        }
    }

    #[test]
    fn each_session_keeps_what_was_written_for_it() {
        let mut composer = Composer::default();
        composer.editor.insert("typed before anything opened");
        composer.show("a");
        assert_eq!(composer.editor.text(), "typed before anything opened", "the first owner keeps it");
        composer.files.push("notes.md".into());
        composer.show("b");
        assert!(composer.editor.text().is_empty() && composer.files.is_empty(), "another session starts empty");
        composer.editor.insert("for b");
        composer.show(&next_of("scout"));
        assert!(composer.editor.text().is_empty());
        composer.show("a");
        assert_eq!(
            (composer.editor.text(), composer.files.as_slice()),
            ("typed before anything opened", &["notes.md".to_owned()][..])
        );
        composer.forget("b");
        composer.show("b");
        assert!(composer.editor.text().is_empty(), "a forgotten draft is gone");
        // What was sent leaves nothing behind to come back.
        composer.show("a");
        composer.editor.take();
        composer.files.clear();
        composer.show("c");
        assert!(!composer.drafts.contains_key("a"));
    }

    #[test]
    fn the_up_arrow_brings_back_earlier_messages() {
        let sent = ["third", "second\nline", "first"];
        let mut composer = Composer::default();
        // Down in an empty box, and either arrow with nothing sent, is the caret's.
        assert!(!composer.recall(false, &sent) && !composer.recall(true, &[]));
        assert!(composer.recall(true, &sent));
        assert_eq!(composer.editor.text(), "third");
        assert!(composer.recall(true, &sent) && composer.recall(true, &sent));
        assert_eq!(composer.editor.text(), "first");
        // The oldest stays, and down comes forward again, to the empty box.
        assert!(composer.recall(true, &sent));
        assert_eq!(composer.editor.text(), "first");
        assert!(composer.recall(false, &sent));
        assert_eq!(composer.editor.text(), "second\nline");
        assert!(composer.recall(false, &sent) && composer.recall(false, &sent));
        assert!(composer.editor.text().is_empty());
        assert!(!composer.recall(false, &sent), "back at the empty box");

        // Changed, it is the user's own: the arrows move the caret in it.
        assert!(composer.recall(true, &sent));
        composer.editor.insert(" time");
        assert!(!composer.recall(true, &sent) && !composer.recall(false, &sent));
        assert_eq!(composer.editor.text(), "third time");
        // Their own words are never replaced, also not ones that match an old message by chance.
        composer.editor.take();
        composer.editor.insert("first");
        assert!(!composer.recall(true, &sent));
        // Emptied, it starts from the newest again; another session's box starts fresh.
        composer.editor.take();
        assert!(composer.recall(true, &sent) && composer.recall(true, &sent));
        composer.show("a");
        composer.show("b");
        composer.show("a");
        assert_eq!(composer.editor.text(), "second\nline", "kept as a draft");
        assert!(!composer.recall(true, &sent), "but no longer one being gone through");
    }

    #[test]
    fn a_long_draft_scrolls_with_the_wheel_and_back_to_the_caret_when_typed_in() {
        use crate::ui::Ui;
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let lines: Vec<String> = (1..=40).map(|n| format!("line {n}")).collect();
        shell.composer.editor.insert(&lines.join("\n"));
        let mut ui = Ui::default();
        paint(&mut shell, &mut ui);
        let at = |shell: &Shell| shell.composer.scroll.position();
        let bottom = at(&shell);
        assert!(bottom > 0.0, "the caret at the end is in view");

        // The wheel over the box goes up through the draft, and stays there.
        let card = shell.composer.card;
        ui.mouse = (card.x + card.w * 0.5, card.y + 40.0);
        ui.scroll = -10_000.0;
        paint(&mut shell, &mut ui);
        for _ in 0..60 {
            paint(&mut shell, &mut ui);
        }
        assert!(at(&shell) < 0.5, "at the top: {}", at(&shell));

        // Typing brings the caret back into view.
        shell.composer.editor.insert("!");
        paint(&mut shell, &mut ui);
        assert!((at(&shell) - bottom).abs() < 0.5, "back at the caret: {} of {bottom}", at(&shell));
    }

    /// Text marked with the mouse in a draft taller than the box: held past its top the draft scrolls up
    /// under the mouse, marking to the line at the edge, never to one out of sight; past its bottom, down.
    #[test]
    fn a_drag_past_the_box_scrolls_the_draft_and_marks_what_shows() {
        use crate::ui::Ui;
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let lines: Vec<String> = (1..=40).map(|n| format!("line {n}")).collect();
        let draft = lines.join("\n");
        shell.composer.editor.insert(&draft);
        let mut ui = Ui::default();
        paint(&mut shell, &mut ui);
        let at = |shell: &Shell| shell.composer.scroll.position();
        let bottom = at(&shell);
        let card = shell.composer.card;
        // Pressed on the text and dragged up past the box: the view goes up a little at a time.
        ui.mouse = (card.x + 40.0, card.y + 30.0);
        ui.press(1.0);
        paint(&mut shell, &mut ui);
        let pressed = shell.composer.editor.cursor();
        // At the box's left edge, so that what is marked starts or ends at a line's start.
        ui.mouse = (card.x + 2.0, card.y - 40.0);
        paint(&mut shell, &mut ui);
        let first = shell.composer.editor.selection();
        assert!(first.start > 0 && first.end == pressed, "marked to the top line that shows: {first:?}");
        let mut seen = vec![at(&shell)];
        for _ in 0..30 {
            paint(&mut shell, &mut ui);
            seen.push(at(&shell));
        }
        assert!(seen.windows(2).all(|two| two[1] <= two[0]) && seen[30] < bottom - 20.0, "on up: {seen:?}");
        assert!(seen[30] > 0.0, "not all at once");
        for _ in 0..600 {
            paint(&mut shell, &mut ui);
        }
        let marked = shell.composer.editor.selection();
        assert!(at(&shell) < 0.5 && marked == (0..pressed), "to the top, marked: {marked:?}");
        // Down past the bottom: back to the end.
        ui.mouse.1 = card.bottom() + 200.0;
        for _ in 0..600 {
            paint(&mut shell, &mut ui);
        }
        assert!((at(&shell) - bottom).abs() < 0.5, "at the end again: {} of {bottom}", at(&shell));
        // To the start of the last line, which is where the mouse is level with.
        assert_eq!(shell.composer.editor.selection(), pressed..draft.len() - "line 40".len());
    }

    #[test]
    fn the_arrows_go_through_what_the_session_was_sent() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        assert!(!shell.recall(true), "no session: nothing was sent");
        signed_in(&mut shell);
        let mut actions = Vec::new();
        for text in ["Fix the bug", "Run the tests", "Run the tests"] {
            shell.send(text, false, Vec::new(), &mut actions);
            let session = shell.current.clone().expect("a session");
            shell.agent_event(&session, atroxabot_core::AgentEvent::TurnEnded { problem: None }, &mut actions);
        }
        // The same message twice in a row is one step back.
        assert!(shell.recall(true));
        assert_eq!(shell.composer.editor.text(), "Run the tests");
        assert!(shell.recall(true));
        assert_eq!(shell.composer.editor.text(), "Fix the bug");
    }

    #[test]
    fn an_at_word_is_found_at_the_caret() {
        assert_eq!(mention_at("@", 1), Some((0, "")));
        assert_eq!(mention_at("see @src/ma and", 11), Some((4, "src/ma")));
        assert_eq!(mention_at("see @src/ma and", 15), None, "the caret left the word");
        assert_eq!(mention_at("mail me@example.com", 19), None, "not after a space");
        assert_eq!(mention_at("é@x", 1), None, "a caret inside a character finds nothing");
        assert_eq!(mention_at("no at here", 5), None);
    }

    #[test]
    fn a_file_is_picked_from_the_list_an_at_opens() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        shell.pending_folder = "/work".into();
        let mut actions = Vec::new();
        shell.composer.editor.insert("fix @");
        shell.mention_typed(&mut actions);
        assert!(matches!(&actions[..], [Action::ListFiles(folder)] if folder == "/work"));
        shell.files_listed("/elsewhere", vec!["lost.rs".into()]);
        assert!(shell.mention_matches().is_empty(), "another folder's files are dropped");
        shell.files_listed("/work", vec!["src/main.rs".into(), "docs/my main notes.md".into(), "README.md".into()]);
        assert_eq!(shell.mention_matches().len(), 3);
        shell.composer.editor.insert("MAIN");
        // The name that starts with what was typed comes first.
        assert_eq!(shell.mention_matches(), ["src/main.rs", "docs/my main notes.md"]);
        shell.take_mention("src/main.rs");
        assert_eq!(shell.composer.editor.text(), "fix @src/main.rs ");
        assert!(shell.mention_matches().is_empty());
        shell.composer.editor.insert("@notes");
        shell.take_mention("docs/my main notes.md");
        assert_eq!(shell.composer.editor.text(), "fix @src/main.rs @\"docs/my main notes.md\" ");
    }

    #[test]
    fn an_at_word_to_the_lead_names_a_session() {
        let scout = Agent::new("Scout");
        let named = |id: &str, title: &str, agent: &str, updated| atroxabot_core::SessionSummary {
            id: id.into(),
            title: title.into(),
            agent: agent.into(),
            updated,
            ..atroxabot_core::SessionSummary::default()
        };
        let sessions = vec![
            named("one", "Fix the parser", &scout.id, 10),
            named("two", "Parser docs", &scout.id, 20),
            named("far", "Parser of another", "other", 30),
            named("new", "", &scout.id, 40),
        ];
        let mut shell = Shell::new(Config::default(), vec![scout], sessions);
        shell.open_lead(&mut Vec::new());
        shell.composer.editor.insert("How far is @PARS");
        assert_eq!(shell.mention_matches(), ["Parser docs", "Fix the parser"], "its own agent's, the last first");
        shell.take_mention("Parser docs");
        assert_eq!(shell.composer.editor.text(), "How far is @\"Parser docs\" ");
    }

    #[test]
    fn an_at_word_goes_up_out_of_the_folder() {
        assert_eq!(outside("src/x"), None);
        assert_eq!(outside(".."), Some(("..", "")));
        assert_eq!(outside("../"), Some(("..", "")));
        assert_eq!(outside("../../web/sr"), Some(("../../web", "sr")));
        assert_eq!(outside("..x"), None);

        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        shell.pending_folder = "/work/app".into();
        let mut actions = Vec::new();
        shell.composer.editor.insert("see @../");
        shell.mention_typed(&mut actions);
        let parent = std::path::Path::new("/work/app").join("..").display().to_string();
        assert!(matches!(&actions[..], [Action::ListEntries(folder)] if *folder == parent));
        shell.files_listed(&parent, vec![".git/".into(), "app/".into(), "web/".into(), "notes.md".into()]);
        assert_eq!(shell.mention_matches(), ["../app/", "../web/", "../notes.md"], "hidden ones left out");
        shell.composer.editor.insert("WE");
        assert_eq!(shell.mention_matches(), ["../web/"]);
        // A folder is written open and lists what is in it.
        shell.take_mention("../web/");
        assert_eq!(shell.composer.editor.text(), "see @../web/");
        actions.clear();
        shell.mention_typed(&mut actions);
        let web = std::path::Path::new("/work/app").join("../web").display().to_string();
        assert!(matches!(&actions[..], [Action::ListEntries(folder)] if *folder == web));
        assert!(shell.mention_matches().is_empty(), "the parent's listing is dropped");
        shell.files_listed(&web, vec!["src/".into(), "README.md".into()]);
        shell.composer.editor.insert("read");
        let first = shell.mention_matches()[0].clone();
        shell.take_mention(&first);
        assert_eq!(shell.composer.editor.text(), "see @../web/README.md ");
        // Back inside the folder, its own files are listed again.
        actions.clear();
        shell.composer.editor.insert("@");
        shell.mention_typed(&mut actions);
        assert!(matches!(&actions[..], [Action::ListFiles(folder)] if folder == "/work/app"));
    }
}
