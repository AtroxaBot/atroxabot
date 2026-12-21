//! What the user sees of an agent's lead: its row over the agent's sessions, the cards it asks them on,
//! the list of its sessions in the side panel, and, in a session it steers, who does. What it does is in
//! `lead.rs`.
//!
//! A session looks the same wherever the lead's page shows one ([`session_row`]): the mark of what it runs
//! on, its title and what it is doing, its model and where it works, and how it stands. In the conversation
//! the sessions the lead starts are rows of one board, once each; whatever else it does with one is a line
//! ([`Line`]) that names the session and says what was done, and what it only looked at is one line for all
//! of it, which opens to the calls. What waits for the user is on the card over the message box and nowhere
//! else.

use std::sync::Arc;

use atroxabot_core::lead::{self, Work};
use atroxabot_core::{Agent, Block, Connection, Entry, Session, ToolUse, tools};
use serde_json::Value;
use winit::window::CursorIcon;

use super::Shell;
use super::lead::{Card, Stand, Worker};
use super::thread::{Around, Thread, card_ground, is_agent, spinner};
use super::widgets::{asking, come_up, veiled};
use crate::app::Action;
use crate::orb::{self, Mood};
use crate::paint::{Color, Painter, Rect, fade, mix};
use crate::text::Align;
use crate::theme::{self, Palette};
use crate::tip::Tip;
use crate::ui::{ButtonStyle, Ui, button, icon, icon_button, id};

/// Most sessions the card that asks to start some names.
const STARTS_SHOWN: usize = 5;
/// Most of the lead's sessions listed in the side panel at once.
const WORKERS_SHOWN: usize = 10;
/// How tall a session is in a list on the page, and in the side panel.
const ROW: f32 = 54.0;
const SIDE_ROW: f32 = 46.0;
/// How tall a line of what the lead did is.
const LINE: f32 = 27.0;
/// Narrower than this, a session's row leaves out its model and its folder.
const FACTS_FROM: f32 = 420.0;
/// What parts the row of a call from the line it is under, where it is kept which of the two are open.
const OWN_ROWS: usize = 1 << 24;
/// How much of a brief shows when the mouse rests on it, in characters.
const BRIEF_SHOWN: usize = 900;

/// What a click on the lead's row does.
pub(super) enum LeadRow {
    /// Opens it.
    Open,
    /// Presses the delete button of its session.
    Delete(String),
}

/// How a session stands, as a small mark centred on `at`: one at work turns, in its agent's `color`.
fn stand_mark(p: &mut Painter, ui: &Ui, at: (f32, f32), stand: Stand, color: Color) {
    let t = p.theme;
    match stand {
        Stand::Working => spinner(p, ui, at, color),
        Stand::Asks => icon::draw(p, icon::QUESTION, at, 13.0, t.text_faint),
        Stand::AsksUser => icon::draw(p, icon::QUESTION, at, 14.0, t.text),
        Stand::Waits => icon::draw(p, icon::HOURGLASS, at, 12.0, t.text_faint),
        Stand::Failed => icon::draw(p, icon::ALERT, at, 13.0, t.danger),
        Stand::Quiet => icon::draw(p, icon::CHECK, at, 13.0, t.text_faint),
    }
}

/// Draws the mark of a provider centred on a place, in a size and in an ink ([`Shell::provider_mark`]).
pub(super) type MarkOf<'a> = &'a dyn Fn(&mut Painter, &Connection, (f32, f32), f32, Color);

/// How a row of a session is drawn: how far the mouse is on it, the colour its state shows in at its right
/// (its agent's; none for one that has none yet), and whether its name is kept from others' eyes (streamer mode).
#[derive(Clone, Copy, Default)]
struct RowLook {
    hover: f32,
    state: Option<Color>,
    veil: bool,
}

/// The session `worker` on a card that asks about it, in `row`, [`ROW`] tall: its provider's mark under the
/// card's own, its title and what it is to do in line with the card's heading, and where it works and what
/// with on the title's line.
fn asked_row(p: &mut Painter, ui: &Ui, row: Rect, worker: &Worker, mark: MarkOf, look: RowLook) {
    let t = p.theme;
    let ground = Rect::new(row.x + 8.0, row.y + 1.0, row.w - 16.0, row.h - 2.0);
    p.rect(ground, fade(t.hover, look.hover), theme::RADIUS);
    let (left, mut right) = (row.x + 42.0, row.right() - 18.0);
    match &worker.provider {
        Some(provider) => mark(p, provider, (row.x + 24.0, row.y + 18.0), 15.0, t.text_muted),
        None => icon::draw(p, icon::MESSAGE, (row.x + 24.0, row.y + 18.0), 15.0, t.text_faint),
    }
    if let Some(color) = look.state {
        stand_mark(p, ui, (right - 7.0, row.y + 18.0), worker.stand, color);
        right -= 24.0;
    }
    let top = row.y + 9.0;
    let wide = right - left;
    let mut title = p.layout(if worker.title.is_empty() { "Untitled" } else { &worker.title }, theme::LABEL, None);
    if row.w >= FACTS_FROM {
        let mut model = p.layout(&worker.model, theme::TINY, None);
        model.truncate(p.fonts, 180.0);
        let mut place = p.layout(&worker.place, theme::TINY, None);
        place.truncate(p.fonts, 112.0);
        let y = model.top_beside(&title, top);
        p.text(&model, right - model.width(), y, t.text_muted);
        right -= model.width() + 14.0;
        p.text(&place, right - place.width(), y, t.text_faint);
        let glyph = if worker.apart { icon::BRANCH } else { icon::FOLDER };
        icon::draw(p, glyph, (right - place.width() - 11.0, row.y + 18.0), 11.0, t.text_faint);
        right -= place.width() + 32.0;
    }
    title.truncate(p.fonts, (right - left).max(0.0));
    if look.veil {
        veiled(p, &title, (left, top), t.text);
    } else {
        p.text(&title, left, top, t.text);
    }
    let mut words = p.layout(&worker.words, theme::SMALL, None);
    words.truncate(p.fonts, wide);
    p.text(&words, left, row.y + 28.0, t.text_muted);
}

/// The session `worker` as a row of a list in `row`, [`ROW`] tall: the mark of its provider, its title over
/// what it is doing or said last, and at the right its model over where it works.
fn session_row(p: &mut Painter, ui: &Ui, row: Rect, worker: &Worker, mark: MarkOf, look: RowLook) {
    let t = p.theme;
    let mid = row.y + row.h * 0.5;
    let square = Rect::new(row.x + 12.0, mid - 15.0, 30.0, 30.0);
    p.rect(square, fade(t.text, 0.05 + 0.03 * look.hover), 9.0);
    let at = (square.x + 15.0, mid);
    match &worker.provider {
        Some(provider) => mark(p, provider, at, 16.0, t.text_muted),
        None => icon::draw(p, icon::MESSAGE, at, 15.0, t.text_faint),
    }
    let left = square.right() + 12.0;
    let mut right = row.right() - 16.0;
    if let Some(color) = look.state {
        stand_mark(p, ui, (right - 7.0, mid), worker.stand, color);
        right -= 28.0;
    }
    if row.w >= FACTS_FROM {
        let mut model = p.layout(&worker.model, theme::TINY, None);
        model.truncate(p.fonts, 180.0);
        let mut place = p.layout(&worker.place, theme::TINY, None);
        place.truncate(p.fonts, 112.0);
        p.text(&model, right - model.width(), row.y + 10.0, t.text_muted);
        p.text(&place, right - place.width(), row.y + 29.0, t.text_faint);
        let glyph = if worker.apart { icon::BRANCH } else { icon::FOLDER };
        icon::draw(p, glyph, (right - place.width() - 11.0, row.y + 37.0), 11.0, t.text_faint);
        right -= model.width().max(place.width() + 18.0) + 18.0;
    }
    let room = (right - left).max(0.0);
    let title = if worker.title.is_empty() { "Untitled" } else { &worker.title };
    let mut title = p.layout(title, theme::LABEL, None);
    title.truncate(p.fonts, room);
    if look.veil {
        veiled(p, &title, (left, row.y + 9.0), t.text);
    } else {
        p.text(&title, left, row.y + 9.0, t.text);
    }
    let mut words = p.layout(&worker.words, theme::TINY, None);
    words.truncate(p.fonts, room);
    p.text(&words, left, row.y + 29.0, words_ink(&t, worker.stand));
}

/// The ink of what a session is doing: what needs the user stands out, what goes on is there to read, and
/// what waits is faint.
fn words_ink(t: &Palette, stand: Stand) -> Color {
    match stand {
        Stand::Failed => t.danger,
        Stand::AsksUser => t.text,
        Stand::Working | Stand::Quiet => t.text_muted,
        Stand::Asks | Stand::Waits => t.text_faint,
    }
}

/// `n` of `what`: `1 session`, `3 sessions`.
fn counted(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

impl Shell {
    /// The row of the lead of `agent` in the sidebar: over its sessions, always in the same place. At its
    /// right, that it needs the user, or how many of its sessions are at work. Returns what was clicked,
    /// which is nothing unless it is `live`. What stands under the open row is the sidebar's to draw.
    pub(super) fn draw_lead_row(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        (row, list): (Rect, Rect),
        agent: &str,
        live: bool,
    ) -> Option<LeadRow> {
        let t = p.theme;
        let lead = self.lead_of(agent).map(|lead| lead.id.as_str());
        let hovered = live && ui.hovered(row) && list.contains(ui.mouse);
        let current = if lead.is_some() { self.current.as_deref() == lead } else { self.leading };
        let hover = ui.anim(id(("lead-row", agent)), f32::from(u8::from(hovered)));
        if !current {
            p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
        }
        let ink = mix(t.text_muted, t.text, if current { 1.0 } else { hover });
        let confirming = lead.is_some() && self.confirm_delete.as_deref() == lead;
        icon::draw(p, icon::LEAD, (row.x + 21.0, row.y + 14.0), 14.0, if confirming { t.danger } else { ink });
        let warning = if confirming { "Delete the lead's chat?" } else { "Lead" };
        p.label(warning, theme::SMALL, row.x + 46.0, row.y + 5.0, if confirming { t.danger } else { ink });

        let (working, needs) = lead.map_or((0, 0), |lead| self.lead_counts(lead));
        let mut clicked = None;
        if let Some(lead) = lead.filter(|_| hovered || confirming) {
            let bin = Rect::new(row.right() - 26.0, row.y + 3.0, 22.0, 22.0);
            let over = bin.contains(ui.mouse) && hovered;
            let ink = match (confirming, over) {
                (true, _) => t.danger,
                (_, true) => t.text,
                _ => t.text_faint,
            };
            icon::draw(p, icon::TRASH, (bin.x + 11.0, bin.y + 11.0), 13.0, ink);
            if over && ui.clicked(bin) {
                clicked = Some(LeadRow::Delete(lead.to_owned()));
            }
        } else if needs > 0 {
            let words = p.layout("Needs you", theme::TINY, None);
            let pill = Rect::new(row.right() - words.width() - 20.0, row.y + 4.0, words.width() + 14.0, 20.0);
            p.pressable(pill, t.accent, 10.0, 0.0);
            p.text(&words, pill.x + 7.0, pill.y + (pill.h - words.height()) * 0.5, t.on_accent);
        } else if working > 0 {
            let words = p.layout(&format!("{working} at work"), theme::TINY, None);
            p.text(&words, row.right() - 10.0 - words.width(), row.y + 7.0, t.text_faint);
        } else if lead.and_then(|lead| self.threads.get(lead)).is_some_and(|thread| thread.busy) {
            let pulse = ui.motion().map_or(1.0, |time| 0.5 + 0.5 * (time * 4.0).sin());
            p.rect(Rect::new(row.right() - 15.0, row.y + 11.0, 6.0, 6.0), fade(t.mark, 0.4 + 0.6 * pulse), 3.0);
        }
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if clicked.is_none() && ui.clicked(row) {
                clicked = Some(LeadRow::Open);
            }
        }
        clicked
    }

    /// The button of the top bar that hands the open session to the agent's lead, ending at `right`: where
    /// there is one, and it does not steer the session already (the tray over the message box then says so). Returns where the bar goes on.
    pub(super) fn draw_steering(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (right, mid): (f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let Some(thread) = self.thread().filter(|thread| thread.loaded && thread.session.lead.is_none()) else {
            return right;
        };
        let session = thread.session.id.clone();
        let has_lead = self.lead_of(&thread.session.agent).is_some() && self.steered(&session).is_none();
        if !has_lead || self.provider_in_use().is_none_or(|provider| provider.kind.is_hands_on()) {
            return right;
        }
        let at = Rect::new(right - 30.0, mid - 15.0, 30.0, 30.0);
        let clicked = icon_button(p, ui, at, icon::LEAD, true);
        ui.tip(id(("steering", &session)), at, || Tip::text("Hand this session to your lead"));
        if clicked {
            self.give_to_lead(&session, actions);
        }
        at.x
    }

    /// The colour of the agent whose page is open.
    fn lead_color(&self) -> Color {
        self.selected_agent().map_or(theme::agent_color("", ""), Self::color_of)
    }

    /// What the message box invites to on the open page, where that has to do with a lead.
    pub(super) fn lead_invites(&self) -> Option<&'static str> {
        if self.on_lead() {
            return Some("Tell the lead what you want done");
        }
        let session = self.current.as_deref()?;
        self.steered(session).map(|_| "Write here and it is yours again")
    }

    /// The row in the tray above the message box that has to do with a lead: that it steers the session,
    /// that this one waits for its turn, or news a stopped lead was not told. It ends at `bottom` in the column
    /// at `x`, `width` wide. Returns where it begins.
    pub(super) fn draw_lead_tray(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, bottom, width): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let Some(session) = self.current.clone() else { return bottom };
        let news = self.news_waits(&session);
        let waits = self.thread().is_some_and(|thread| {
            !thread.busy && !thread.desk.due && thread.session.led.as_ref().is_some_and(|led| !led.waiting.is_empty())
        });
        let (glyph, words, label) = match self.led(&session).map(|(_, held)| held) {
            Some(false) if waits => {
                (icon::HOURGLASS, "Starts when another of your lead's sessions is done".to_owned(), "Start now")
            }
            Some(false) => (icon::LEAD, "Your lead steers this session".to_owned(), "Release"),
            _ if news > 0 => {
                let wait = if news == 1 { "waits" } else { "wait" };
                (icon::HISTORY, format!("The lead stopped: {} {wait} for it", counted(news, "session")), "Let it go on")
            }
            _ => return bottom,
        };
        let t = p.theme;
        let tray = Rect::new(x + 12.0, bottom - 42.0, width - 24.0, 42.0);
        let shadow = Rect::new(tray.x + 6.0, tray.y + 6.0, tray.w - 12.0, tray.h);
        p.shadow(shadow, fade(t.shadow, 0.45), theme::RADIUS, 16.0);
        p.bordered(tray, t.surface, theme::RADIUS, 1.0, t.border);
        let mid = tray.y + tray.h * 0.5;
        icon::draw(p, glyph, (tray.x + 18.0, mid), 13.0, t.text_faint);
        let label = p.layout(label, theme::TINY, None);
        let at = Rect::new(tray.right() - label.width() - 20.0, mid - 12.0, label.width() + 12.0, 24.0);
        let hovered = ui.hovered(at);
        let hover = ui.anim(id(("lead-tray", &session)), f32::from(u8::from(hovered)));
        p.rect(at, fade(t.hover, hover), theme::RADIUS_SM);
        p.text(&label, at.x + 6.0, mid - label.height() * 0.5, mix(t.text_muted, t.text, hover));
        let mut words = p.layout(&words, theme::SMALL, None);
        words.truncate(p.fonts, at.x - tray.x - 44.0);
        p.text(&words, tray.x + 34.0, mid - words.height() * 0.5, t.text_muted);
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(at) {
                match glyph {
                    icon::LEAD => self.take_back(&session, actions),
                    icon::HOURGLASS => self.start_now(&session, actions),
                    _ => self.go_on_with_news(&session, actions),
                }
            }
        }
        tray.y - 8.0
    }

    /// The frame of a card on which the lead asks something, ending at `bottom` and `tall`, with `title`
    /// over it. Returns the card.
    fn lead_card(p: &mut Painter, (x, bottom, width): (f32, f32, f32), tall: f32, title: &str) -> Rect {
        let t = p.theme;
        let card = Rect::new(x, bottom - tall, width, tall);
        asking(p, card);
        icon::draw(p, icon::LEAD, (card.x + 24.0, card.y + 25.0), 16.0, t.text);
        let mut title = p.layout(title, theme::LABEL, None);
        title.truncate(p.fonts, width - 64.0);
        p.text(&title, card.x + 42.0, card.y + 16.0, t.text);
        card
    }

    /// The answers at the foot of such a card: yes, `more` (another yes) where there is one, and no.
    fn lead_answers(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        card: Rect,
        (yes, more): (&str, Option<&str>),
        actions: &mut Vec<Action>,
    ) {
        let y = card.bottom() - 42.0;
        let mut right = card.right() - 16.0;
        let mut answer = None;
        let mut offer = |p: &mut Painter, ui: &mut Ui, label: &str, style: ButtonStyle| {
            let w = p.layout(label, theme::LABEL, None).width() + 32.0;
            right -= w;
            let clicked = button(p, ui, Rect::new(right, y, w, 30.0), label, style, true);
            right -= 8.0;
            clicked
        };
        if offer(p, ui, &format!("{yes}  ↵"), ButtonStyle::Primary) {
            answer = Some((true, false));
        }
        if let Some(more) = more
            && offer(p, ui, more, ButtonStyle::Secondary)
        {
            answer = Some((true, true));
        }
        // What is written in the message box goes along with a no, as the reason.
        let written = !self.composer.editor.text().trim().is_empty();
        if offer(p, ui, if written { "No, with reason" } else { "Not now" }, ButtonStyle::Ghost) {
            answer = Some((false, false));
        }
        if let Some((yes, always)) = answer {
            self.answer_lead(yes, always, actions);
        }
    }

    /// The card on which the lead asks for the sessions `asked` of the user's, each with what for, ending at
    /// `bottom`: a click on a session's row opens it. Returns its top.
    pub(super) fn draw_access(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, bottom, width): (f32, f32, f32),
        asked: &[(String, String)],
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        // What for is said over the row of one; of several, each row says its own.
        let why =
            asked.first().filter(|_| asked.len() == 1).map(|(_, why)| p.layout(why, theme::SMALL, Some(width - 58.0)));
        let tall = why.as_ref().map_or(0.0, |why| why.height().min(4.0 * why.line_height()) + 14.0);
        let shown = asked.len().min(STARTS_SHOWN);
        let more = asked.len() - shown;
        let list = shown as f32 * ROW + if more > 0 { 30.0 } else { 0.0 };
        let heading = match asked.len() {
            1 => "The lead asks for a session of yours".to_owned(),
            several => format!("The lead asks for {several} sessions of yours"),
        };
        let since = p.here();
        let card = Self::lead_card(p, (x, bottom, width), 42.0 + tall + list + 56.0, &heading);
        if let Some(why) = &why {
            let area = Rect::new(card.x + 42.0, card.y + 40.0, width - 58.0, tall - 14.0);
            let clip = p.push_clip(area);
            p.text(why, area.x, area.y, t.text_muted);
            p.set_clip(clip);
        }
        let board = Rect::new(card.x, card.y + 42.0 + tall, width, list);
        let mut open = None;
        for (at, (session, why)) in asked[..shown].iter().enumerate() {
            let row = Rect::new(board.x, board.y + at as f32 * ROW, board.w, ROW);
            let hovered = ui.hovered(row);
            let hover = ui.anim(id(("access-row", session)), f32::from(u8::from(hovered)));
            if at > 0 {
                p.rect(Rect::new(row.x + 42.0, row.y, row.w - 60.0, 1.0), t.border, 0.0);
            }
            if let Some(mut worker) = self.worker(session, &[]) {
                if asked.len() > 1 {
                    worker.words.clone_from(why);
                }
                let mark = |p: &mut Painter, provider: &Connection, at: (f32, f32), size: f32, ink: Color| {
                    self.provider_mark(p, provider, at, size, ink);
                };
                let look = RowLook { hover, state: Some(self.lead_color()), veil: self.config.streamer && !hovered };
                asked_row(p, ui, row, &worker, &mark, look);
            }
            ui.tip(id(("access-open", session)), row, || Tip::text("Look at it first"));
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    open = Some(session.clone());
                }
            }
        }
        if more > 0 {
            let row = board.y + shown as f32 * ROW;
            p.rect(Rect::new(board.x + 42.0, row, board.w - 60.0, 1.0), t.border, 0.0);
            p.label(&format!("and {more} more"), theme::TINY, board.x + 42.0, row + 7.0, t.text_faint);
        }
        if let Some(session) = open {
            self.open_session(&session, actions);
            return card.y - 6.0;
        }
        let yes = if asked.len() == 1 { "Hand it over" } else { "Hand them over" };
        self.lead_answers(p, ui, card, (yes, None), actions);
        come_up(p, ui, since, id(("lead-card", &heading)));
        card.y - 6.0
    }

    /// The card on which the lead asks to start the sessions `new`, ending at `bottom`: what each is about,
    /// what it thinks with and where it works. Returns its top.
    pub(super) fn draw_starts(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, bottom, width): (f32, f32, f32),
        new: &[Arc<Session>],
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let shown = new.len().min(STARTS_SHOWN);
        let more = new.len() - shown;
        let list = shown as f32 * ROW + if more > 0 { 30.0 } else { 0.0 };
        let heading = if new.len() == 1 {
            "The lead wants to start a session".to_owned()
        } else {
            format!("The lead wants to start {} sessions", new.len())
        };
        let since = p.here();
        let card = Self::lead_card(p, (x, bottom, width), 42.0 + list + 56.0, &heading);
        let board = Rect::new(card.x, card.y + 42.0, width, list);
        let mark = |p: &mut Painter, provider: &Connection, at: (f32, f32), size: f32, ink: Color| {
            self.provider_mark(p, provider, at, size, ink);
        };
        for (at, session) in new[..shown].iter().enumerate() {
            let row = Rect::new(board.x, board.y + at as f32 * ROW, board.w, ROW);
            if at > 0 {
                p.rect(Rect::new(row.x + 42.0, row.y, row.w - 60.0, 1.0), t.border, 0.0);
            }
            asked_row(p, ui, row, &self.to_start(session), &mark, RowLook::default());
            // All of what it is told, and where exactly it works.
            ui.tip(id(("brief", &session.id)), row, || {
                let brief = session.led.as_ref().map(|led| led.waiting.as_str()).unwrap_or_default();
                let brief = match brief.char_indices().nth(BRIEF_SHOWN) {
                    Some((end, _)) => format!("{}…", &brief[..end]),
                    None => brief.to_owned(),
                };
                let folder = if session.workdir.is_empty() { "In no folder" } else { &session.workdir };
                Tip::text(format!("{brief}\n\n{folder}"))
            });
        }
        if more > 0 {
            let row = board.y + shown as f32 * ROW;
            p.rect(Rect::new(board.x + 42.0, row, board.w - 60.0, 1.0), t.border, 0.0);
            p.label(&format!("and {more} more"), theme::TINY, board.x + 42.0, row + 7.0, t.text_faint);
        }
        let yes = if new.len() == 1 { "Start it".to_owned() } else { format!("Start {}", new.len()) };
        self.lead_answers(p, ui, card, (&yes, Some("Always in this chat")), actions);
        come_up(p, ui, since, id(("lead-card", &heading)));
        card.y - 6.0
    }

    /// The sessions of the lead whose page is open, in the side panel: how each stands and what it is
    /// doing. A click opens one; one at work can be stopped from its row. Returns where the list ends
    /// (`y` itself when there are none).
    pub(super) fn draw_workers(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, width): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let Some(lead) = self.thread().filter(|thread| thread.session.lead.is_some()) else { return y };
        let lead = lead.session.id.clone();
        let workers = self.workers(&lead);
        if workers.is_empty() {
            return y;
        }
        let working = workers.iter().filter(|worker| worker.stand == Stand::Working).count();
        let count = if working > 0 { format!("{working} at work") } else { workers.len().to_string() };
        y = super::panel::section(p, (x, y, width), "Sessions", &count);
        let (mut open, mut stop, color) = (None, None, self.lead_color());
        for worker in workers.iter().take(WORKERS_SHOWN) {
            let row = Rect::new(x - 8.0, y - 4.0, width + 16.0, SIDE_ROW - 2.0);
            let hovered = ui.hovered(row);
            let hover = ui.anim(id(("worker", &worker.id)), f32::from(u8::from(hovered)));
            p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
            let mark = (x + 8.0, row.y + row.h * 0.5);
            match &worker.provider {
                Some(provider) => self.provider_mark(p, provider, mark, 16.0, t.text_muted),
                None => icon::draw(p, icon::MESSAGE, mark, 15.0, t.text_faint),
            }
            let left = x + 28.0;
            let square = Rect::new(row.right() - 28.0, row.y + 11.0, 22.0, 22.0);
            let stops = hovered && matches!(worker.stand, Stand::Working | Stand::Asks | Stand::AsksUser);
            let right = if stops { square.x - 4.0 } else { x + width };
            if !stops {
                stand_mark(p, ui, (right - 7.0, row.y + 13.0), worker.stand, color);
            }
            let mut title = p.layout(&worker.title, theme::SMALL, None);
            title.truncate(p.fonts, right - left - 22.0);
            // As in the sidebar, what the user works on elsewhere is theirs to show.
            let ink = mix(t.text_muted, t.text, hover.max(0.7));
            if self.config.streamer && !hovered {
                veiled(p, &title, (left, row.y + 4.0), ink);
            } else {
                p.text(&title, left, row.y + 4.0, ink);
            }
            let mut model = p.layout(&worker.model, theme::TINY, None);
            model.truncate(p.fonts, 130.0);
            p.text(&model, right - model.width(), row.y + 23.0, t.text_faint);
            let mut words = p.layout(&worker.words, theme::TINY, None);
            words.truncate(p.fonts, (right - left - model.width() - 12.0).max(0.0));
            let ink = if worker.stand == Stand::Quiet { t.text_faint } else { words_ink(&t, worker.stand) };
            p.text(&words, left, row.y + 23.0, ink);
            ui.tip(id(("worker-at", &worker.id)), row, || {
                let provider = worker.provider.as_ref().map(|provider| provider.name.as_str()).unwrap_or_default();
                let facts = [provider, &worker.model, &worker.place];
                Tip::text(facts.into_iter().filter(|fact| !fact.is_empty()).collect::<Vec<_>>().join(" · "))
            });
            if stops && super::panel::stop_control(p, ui, square, id(("stop-worker", &worker.id))) {
                stop = Some(worker.id.clone());
            } else if hovered && !(stops && ui.hovered(square)) {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    open = Some(worker.id.clone());
                }
            }
            y += SIDE_ROW;
        }
        let hidden = workers.len().saturating_sub(WORKERS_SHOWN);
        if hidden > 0 {
            p.label(&format!("{hidden} more"), theme::TINY, x + 28.0, y, t.text_faint);
            y += 20.0;
        }
        if let Some(session) = open {
            self.open_session(&session, actions);
        } else if let Some(session) = stop {
            self.stop_session(&session, actions);
        }
        y + 6.0
    }

    /// The page of a lead nobody has written to yet: what it is for.
    pub(super) fn draw_lead_welcome(&mut self, p: &mut Painter, ui: &mut Ui, area: Rect, agent: &Agent, color: Color) {
        let t = p.theme;
        let center = area.x + area.w * 0.5;
        let top = area.y + (area.h * 0.5 - 160.0).max(24.0);
        let appear = ui.appear(id(("lead-welcome", &agent.id)));
        let face = (center, top + 48.0 - 8.0 * (1.0 - appear));
        orb::agent(p, &agent.portrait, face, 84.0, color, Mood::Idle, ui.motion());
        let title = p.layout("One chat for everything", theme::TITLE, None);
        p.text(&title, center - title.width() * 0.5, top + 112.0, fade(t.text, appear));
        let mut y = top + 112.0 + title.height() + 6.0;
        let wide = (area.w - 64.0).min(480.0);
        let about = format!(
            "The lead knows every session {} has, in every project. Say what you want done: it starts sessions, \
             steers and checks them, and comes to you only when it needs you.",
            agent.name
        );
        let about = p.layout(&about, theme::BODY, Some(wide));
        p.text_aligned(&about, center - wide * 0.5, y, Align::Center, wide, fade(t.text_muted, appear));
        y += about.height() + 24.0;
        let provider = self.provider_in_use();
        let hands_on = provider.as_ref().is_some_and(|provider| provider.kind.is_hands_on());
        let thinks = match &provider {
            Some(provider) if hands_on => {
                format!("{} is only for messages you write yourself: pick another provider above", provider.name)
            }
            Some(provider) => {
                format!("{} · {}", provider.name, self.model_in_use(provider, &agent.model).label)
            }
            None => "No provider".to_owned(),
        };
        let mut line = p.layout(&thinks, theme::SMALL, None);
        line.truncate(p.fonts, (area.w - 120.0).min(520.0));
        let x = center - f32::midpoint(line.width(), 24.0);
        let ink = fade(if hands_on { t.text } else { t.text_faint }, appear);
        match &provider {
            Some(provider) => self.provider_mark(p, provider, (x + 7.0, y + 9.0), 14.0, ink),
            None => icon::draw(p, icon::ALERT, (x + 7.0, y + 9.0), 14.0, ink),
        }
        p.text(&line, x + 24.0, y, ink);
    }
}

/// A line of the lead's conversation about one session: what the session is called, and what was done with
/// it or happened to it.
struct Line<'a> {
    /// What tells it from every other line, for its hover.
    key: u64,
    glyph: char,
    ink: Color,
    title: &'a str,
    words: &'a str,
    /// Whether the session is there to open.
    opens: bool,
}

/// Draws `line` at `(x, y)`, [`LINE`] tall. Returns whether it was clicked.
fn draw_line(p: &mut Painter, ui: &mut Ui, line: &Line, (x, y, width): (f32, f32, f32)) -> bool {
    let t = p.theme;
    let row = Rect::new(x - 8.0, y, width + 16.0, LINE);
    let view = p.clip();
    // Out of sight, it is its height and nothing more.
    if row.bottom() < view.y || row.y > view.bottom() || view.w <= 0.0 {
        return false;
    }
    let hovered = line.opens && ui.hovered(row) && view.contains(ui.mouse);
    let hover = ui.anim(line.key, f32::from(u8::from(hovered)));
    p.rect(row, fade(t.hover, hover * 0.8), theme::RADIUS_SM);
    let mid = row.y + row.h * 0.5;
    icon::draw(p, line.glyph, (x + 7.0, mid), 13.0, line.ink);
    let mut title = p.layout(if line.title.is_empty() { "A deleted session" } else { line.title }, theme::SMALL, None);
    title.truncate(p.fonts, width * 0.5);
    let top = (mid - title.height() * 0.5).round();
    p.text(&title, x + 22.0, top, mix(t.text_muted, t.text, hover));
    let left = x + 22.0 + title.width() + 8.0;
    let mut words = p.layout(line.words, theme::SMALL, None);
    words.truncate(p.fonts, (x + width - left).max(0.0));
    p.text(&words, left, top, t.text_faint);
    if hovered {
        ui.cursor = CursorIcon::Pointer;
    }
    hovered && ui.clicked(row)
}

/// How a call of the lead's shows in its conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shown {
    /// A session it started: a row of the board.
    Board,
    /// It waits for the user, on the card over the message box, or for an answer that is a moment away.
    Nothing,
    /// Something it did with a session: a line of its own.
    Line,
    /// It only looked: one line with those around it.
    Look,
    /// As in any session.
    Row,
}

/// A reply of a lead's as it is drawn: its place in the conversation, what came before it, its pieces, and
/// whether it is still being written.
#[derive(Clone, Copy)]
pub(super) struct Told<'a> {
    pub base: usize,
    pub before: &'a [Entry],
    pub blocks: &'a [Block],
    pub live: bool,
}

impl<'a> Told<'a> {
    /// The call that is the piece `at`, if it is one.
    fn call(&self, at: usize) -> Option<&'a ToolUse> {
        match self.blocks.get(at) {
            Some(Block::Tool(call)) => Some(call),
            _ => None,
        }
    }
}

/// `said` with `more` after it, as a list in words.
fn and_then(said: &mut String, more: &str) {
    if !said.is_empty() {
        said.push_str(", ");
    }
    said.push_str(more);
}

/// How the lead's calls and the news it gets look in its conversation.
impl Thread {
    /// Whether what the lead asked for with the call for `session` still waits for the user's yes.
    fn waits_for_user(&self, session: &str) -> bool {
        self.desk.cards.iter().any(|card| match card {
            Card::Start(new) => new.id == session,
            Card::Access { session: of, .. } => of == session,
            Card::Passed { .. } => false,
        })
    }

    /// Whether the request of `session` that `call` settled was left to the user, who has it before them still.
    fn left_with_user(&self, call: &ToolUse, session: &str) -> bool {
        // The input is read only where there is such a card.
        let passed = self.desk.cards.iter().filter_map(|card| match card {
            Card::Passed { session: of, ask, .. } if of == session => Some(ask.as_str()),
            _ => None,
        });
        passed.into_iter().any(|ask| lead::request(&call.input).is_some_and(|request| request == ask))
    }

    /// How the piece `at` of a lead's reply shows, when it is a call.
    pub(super) fn shows_as(&mut self, told: Told, at: usize) -> Option<Shown> {
        let (call, key) = (told.call(at)?, (told.base, at));
        if let Some(work) = self.work(key, call) {
            return Some(match (work.tool, &call.output) {
                (_, None) => Shown::Nothing,
                (lead::START | lead::ACCESS, _) if self.waits_for_user(&work.id) => Shown::Nothing,
                (lead::SETTLE, _) if self.left_with_user(call, &work.id) => Shown::Nothing,
                (lead::START, _) if !call.is_error => Shown::Board,
                _ => Shown::Line,
            });
        }
        // What it changes itself, what it asks, what the user refused, and what it did to a pull request
        // show as in any session.
        let stands_out = call.denied
            || call.name == super::question::TOOL
            || is_agent(call)
            || self.row(key, call).changed.is_some()
            || self.pull(key, call, Some((told.before, &told.blocks[..at]))).is_some();
        Some(if stands_out { Shown::Row } else { Shown::Look })
    }

    /// Draws what begins at the piece `first` of a lead's reply, when it is one or more calls that show in a
    /// way of their own: the sessions it started on one board, what it only looked at as one line, anything
    /// else as a line each. Returns the piece after them and where they end; `None` for a piece that shows as
    /// in any session.
    pub(super) fn draw_led(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (told, first): (Told, usize),
        (x, y, width): (f32, f32, f32),
        around: Around,
    ) -> Option<(usize, f32)> {
        let kind = self.shows_as(told, first).filter(|kind| *kind != Shown::Row)?;
        let (mut calls, mut next) = (Vec::new(), first);
        while let Some(block) = told.blocks.get(next) {
            match self.shows_as(told, next) {
                Some(shown) if shown == kind => calls.push(next),
                // What waits elsewhere, or says nothing, parts no board and no line.
                Some(Shown::Nothing) => {}
                None if matches!(block, Block::Text { text } if text.trim().is_empty()) => {}
                _ => break,
            }
            next += 1;
        }
        let end = match kind {
            Shown::Board => self.draw_board(p, ui, (told, &calls), (x, y, width), around),
            Shown::Look => self.draw_looks(p, ui, (told, &calls), (x, y, width), around),
            Shown::Line => {
                let mut top = y - 4.0;
                for at in calls {
                    self.draw_deed(p, ui, (told, at), (x, top, width), around);
                    top += LINE;
                }
                top + 9.0
            }
            Shown::Nothing | Shown::Row => y,
        };
        Some((next, end))
    }

    /// The sessions the `calls` started, a row each, and how they stand now. A click opens one.
    fn draw_board(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (told, calls): (Told, &[usize]),
        (x, y, width): (f32, f32, f32),
        around: Around,
    ) -> f32 {
        let t = p.theme;
        let board = Rect::new(x - 8.0, y, width + 16.0, calls.len() as f32 * ROW);
        let end = board.bottom() + 16.0;
        let view = p.clip();
        // Out of sight, it is its height and nothing more.
        if board.bottom() < view.y || board.y > view.bottom() || view.w <= 0.0 {
            return end;
        }
        p.rect(board, card_ground(&t), theme::RADIUS_LG);
        for (nth, &at) in calls.iter().enumerate() {
            let row = Rect::new(board.x, board.y + nth as f32 * ROW, board.w, ROW);
            let key = (told.base, at);
            let Some(work) = told.call(at).and_then(|call| self.work(key, call)) else { continue };
            let worker = (around.worker)(&work.id);
            let hovered = worker.is_some() && ui.hovered(row) && view.contains(ui.mouse);
            let hover = ui.anim(id(("board", key)), f32::from(u8::from(hovered)));
            let inner = Rect::new(row.x + 4.0, row.y + 4.0, row.w - 8.0, row.h - 8.0);
            p.rect(inner, fade(t.hover, hover), theme::RADIUS);
            if nth > 0 {
                p.rect(Rect::new(row.x + 1.0, row.y, row.w - 2.0, 1.0), t.border, 0.0);
            }
            let Some(worker) = worker else {
                gone_row(p, row, &work);
                continue;
            };
            session_row(p, ui, row, &worker, around.mark, RowLook { hover, state: Some(around.color), veil: false });
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    self.clicked_session = Some(worker.id);
                }
            }
        }
        end
    }

    /// What the lead did with one session by the call at `at`, as a line. A click opens the session.
    fn draw_deed(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (told, at): (Told, usize),
        place: (f32, f32, f32),
        around: Around,
    ) {
        let key = (told.base, at);
        let Some(call) = told.call(at) else { return };
        let Some(work) = self.work(key, call) else { return };
        let worker = (around.worker)(&work.id);
        // What the call failed on is said where what it did would be.
        let failed = call.output.as_deref().filter(|_| call.is_error);
        let failed = failed.map(|why| format!("not done: {}", why.lines().next().unwrap_or_default()));
        let glyph = match work.tool {
            _ if failed.is_some() => icon::ALERT,
            lead::MESSAGE => icon::SEND,
            lead::ACCESS => icon::LEAD,
            lead::MODEL => icon::BRAIN,
            lead::STOP => icon::X,
            _ if work.about.starts_with("refused") => icon::X,
            _ if work.about.starts_with("left") => icon::QUESTION,
            _ => icon::CHECK,
        };
        let line = Line {
            key: id(("deed", key)),
            glyph,
            ink: p.theme.text_faint,
            title: worker.as_ref().map_or(work.title.as_str(), |worker| worker.title.as_str()),
            words: failed.as_deref().unwrap_or(&work.about),
            opens: worker.is_some(),
        };
        if draw_line(p, ui, &line, place) {
            self.clicked_session = worker.map(|worker| worker.id);
        }
    }

    /// What the lead only looked at with the `calls`, as one line: what it is looking at while it is, and all
    /// of it after. A click opens it to the calls.
    fn draw_looks(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (told, calls): (Told, &[usize]),
        (x, y, width): (f32, f32, f32),
        around: Around,
    ) -> f32 {
        let t = p.theme;
        let key = (told.base, calls.first().copied().unwrap_or_default());
        let open = self.open.contains(&key);
        let row = Rect::new(x - 8.0, y - 4.0, width + 16.0, LINE);
        let view = p.clip();
        if row.bottom() >= view.y && row.y <= view.bottom() && view.w > 0.0 {
            let hovered = ui.hovered(row) && view.contains(ui.mouse);
            let hover = ui.anim(id(("looks", key)), f32::from(u8::from(hovered || open)));
            p.rect(row, fade(t.hover, hover * 0.8), theme::RADIUS_SM);
            let mid = row.y + row.h * 0.5;
            let ink = mix(t.text_faint, t.text_muted, hover);
            let calling = calls.iter().rev().filter_map(|&at| told.call(at));
            let said = if let Some(call) = calling.filter(|_| told.live).find(|call| call.output.is_none()) {
                spinner(p, ui, (x + 7.0, mid), around.color);
                looking_at(call, around)
            } else {
                icon::draw(p, icon::SEARCH, (x + 7.0, mid), 13.0, ink);
                self.looked_at((told, calls), around)
            };
            let mut words = p.layout(&said, theme::SMALL, None);
            words.truncate(p.fonts, width - 50.0);
            p.text(&words, x + 22.0, (mid - words.height() * 0.5).round(), ink);
            let chevron = if open { icon::CHEVRON_DOWN } else { icon::CHEVRON_RIGHT };
            let at = (x + 22.0 + words.width() + 11.0, mid);
            icon::draw(p, chevron, at, 12.0, fade(t.text_faint, 0.3 + 0.7 * hover));
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) && !self.open.remove(&key) {
                    self.open.insert(key);
                }
            }
        }
        if !open {
            return row.bottom() + 9.0;
        }
        let top = row.bottom() + 6.0;
        let mut end = top;
        for &at in calls {
            if let Some(call) = told.call(at) {
                // The first call's own row opens apart from the line it is under.
                let own = (told.base, at + OWN_ROWS);
                end = self.draw_tool(p, ui, (own, call, told.live), (x + 22.0, end, width - 22.0), around);
            }
        }
        p.rect(Rect::new(x + 6.0, top, 2.0, end - top - 6.0), t.border_strong, 1.0);
        end + 8.0
    }

    /// What the `calls` looked at, in one sentence: the sessions by their names, the rest counted.
    fn looked_at(&mut self, (told, calls): (Told, &[usize]), around: Around) -> String {
        let (mut said, mut read, mut failed) = (String::new(), Vec::new(), 0);
        let (mut listed, mut searched, mut models) = (false, false, false);
        // Files, commands, searches and the rest: how many, and what the first was on.
        let mut counts = <[(usize, String); 4]>::default();
        for &at in calls {
            let Some(call) = told.call(at) else { continue };
            failed += usize::from(call.is_error);
            let row = self.row((told.base, at), call);
            match lead::tool(&call.name) {
                Some(lead::LIST) => listed = true,
                Some(lead::SEARCH) => searched = true,
                Some(lead::MODELS) => models = true,
                Some(_) => {
                    let title = (around.worker)(&row.session).map(|worker| worker.title);
                    let title = title.filter(|title| !title.is_empty()).unwrap_or_else(|| "a session".to_owned());
                    if !read.contains(&title) {
                        read.push(title);
                    }
                }
                None => {
                    let kind = match row.icon {
                        icon::FILE => 0,
                        icon::TERMINAL => 1,
                        icon::SEARCH => 2,
                        _ => 3,
                    };
                    if counts[kind].0 == 0 {
                        counts[kind].1.clone_from(&row.about);
                    }
                    counts[kind].0 += 1;
                }
            }
        }
        if listed {
            and_then(&mut said, "looked at the sessions");
        }
        if searched {
            and_then(&mut said, "searched the sessions");
        }
        if models {
            and_then(&mut said, "looked at the models");
        }
        if !read.is_empty() {
            and_then(&mut said, &format!("read {}", read.join(" and ")));
        }
        for (kind, (n, first)) in counts.into_iter().enumerate() {
            let words = match (kind, n) {
                (_, 0) => continue,
                (0, 1) => format!("read {}", first.rsplit(['/', '\\']).next().unwrap_or_default()),
                (0, _) => format!("read {n} files"),
                (1, 1) => format!("ran {first}"),
                (1, _) => format!("ran {n} commands"),
                (2, 1) => format!("searched for {first}"),
                (2, _) => format!("searched {n} times"),
                (_, 1) => "used a tool".to_owned(),
                _ => format!("used {n} tools"),
            };
            and_then(&mut said, &words);
        }
        if failed > 0 {
            and_then(&mut said, &format!("{failed} failed"));
        }
        let mut letters = said.chars();
        letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
    }

    /// News of its sessions that the app gave the lead: a line for each, which opens the session.
    /// Returns where it ends.
    pub(super) fn draw_news(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (index, text): (usize, &str),
        (x, mut y, width): (f32, f32, f32),
    ) -> f32 {
        let t = p.theme;
        for (at, line) in text.lines().enumerate() {
            let (title, session, words) = lead::news_line(line).unwrap_or((line, "", ""));
            let (glyph, ink) = match words {
                "finished" => (icon::CHECK, t.text_faint),
                "failed" => (icon::ALERT, t.danger),
                words if words.starts_with("asks") => (icon::QUESTION, t.text_muted),
                _ => (icon::LEAD, t.text_faint),
            };
            let line = Line { key: id(("news", index, at)), glyph, ink, title, words, opens: !session.is_empty() };
            if draw_line(p, ui, &line, (x, y, width)) {
                self.clicked_session = Some(session.to_owned());
            }
            y += LINE;
        }
        y + 9.0
    }
}

/// What the lead is looking at with `call`, which was not answered yet.
fn looking_at(call: &ToolUse, around: Around) -> String {
    let input = serde_json::from_str::<Value>(&call.input).unwrap_or(Value::Null);
    match lead::tool(&call.name) {
        Some(lead::LIST) => "Looking at the sessions".to_owned(),
        Some(lead::SEARCH) => "Searching the sessions".to_owned(),
        Some(_) => {
            let session = lead::about(&call.name, &input).map(|(session, _)| session).unwrap_or_default();
            format!("Reading {}", (around.worker)(&session).map_or("a session".to_owned(), |worker| worker.title))
        }
        None => tools::doing(&call.name, &input),
    }
}

/// The row of a session a board names that is not there: turned down, or deleted since.
fn gone_row(p: &mut Painter, row: Rect, work: &Work) {
    let t = p.theme;
    let mid = row.y + row.h * 0.5;
    let square = Rect::new(row.x + 12.0, mid - 15.0, 30.0, 30.0);
    p.rect(square, fade(t.text, 0.03), 9.0);
    icon::draw(p, icon::X, (square.x + 15.0, mid), 14.0, t.text_faint);
    let mut title = p.layout(&work.title, theme::LABEL, None);
    title.truncate(p.fonts, row.w - 80.0);
    p.text(&title, square.right() + 12.0, row.y + 9.0, t.text_faint);
    p.label("Not started, or deleted since", theme::TINY, square.right() + 12.0, row.y + 29.0, t.text_faint);
}
