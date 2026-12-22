//! The sidebar: the agents, one under the other, and the one looked at open on a sheet of its own, with its
//! sessions under it; the search and a new agent are icons over them, the settings and the statistics icons
//! at the foot.
//!
//! Choosing an agent folds the one that was open and opens the other in one movement. Agents and sessions
//! stand in the order the user drags them into (a new session starts on top, and none moves by itself): a
//! row is taken hold of anywhere, follows the mouse while the others make room, and slides into its place
//! when it is let go. Esc puts it back where it was. While an agent is carried the open one is folded, so
//! that what it goes past is agents.
//!
//! A session is carried past its own agent too: another one it is over takes on a breath of its colour, opens
//! when the session is held there for a moment, and has it where it is let go ([`Shell::give_session`]). While
//! it is carried nothing folds, so that no agent moves away under the mouse.

use atroxabot_core::{Agent, SessionSummary, unix_now};
use winit::window::CursorIcon;

use super::agent_form::AgentForm;
use super::lead_page::LeadRow;
use super::settings::{Settings, Tab};
use super::thread::Thread;
use super::widgets::veiled;
use super::{Modal, Shell, ago};
use crate::app::Action;
use crate::orb::{self, Mood};
use crate::paint::{Painter, Rect, fade, mix};
use crate::theme;
use crate::tip::Tip;
use crate::ui::{DRAG_SCROLL, Ui, icon, icon_button, id, past};

/// Height of an agent's row.
const AGENT_H: f32 = 54.0;
/// Height of a session's row.
const SESSION_H: f32 = 30.0;
/// Space between the sidebar's edge and its rows.
const INSET: f32 = theme::GAP;
/// Space between the open agent's sheet and the rows on it.
const INNER: f32 = 6.0;
/// Where the words of a row begin, from the sheet's edge: an agent's name, and under it its sessions'.
const WORDS: f32 = 52.0;
/// Where the middle of the column before them is: a face, and under it what a session is doing.
const MARKS: f32 = 27.0;
/// Room on the sheet under its last session.
const FOOT: f32 = 4.0;
/// How far a held row moves before it is dragged and not clicked.
const DRAG_SLACK: f32 = 4.0;
/// How far a carried row may be pulled past the ends of its list.
const OVERPULL: f32 = 7.0;
/// How near the list's end the mouse carries a row for the list to scroll on under it.
const SCROLL_EDGE: f32 = 26.0;
/// How long a session is held over an agent before that one opens for it, in seconds.
const PEEK: f32 = 0.45;
/// The keys that turn streamer mode on and off ([`Shell::key`]).
const STREAMER_KEYS: &str = if cfg!(target_os = "macos") { "Cmd+Shift+H" } else { "Ctrl+Shift+H" };

/// What is taken hold of in the sidebar, by id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Held {
    Agent(String),
    Session(String),
}

/// A row held with the mouse.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Drag {
    pub held: Held,
    /// How far under the row's top the mouse has it.
    grab: f32,
    /// The place it had when it was taken hold of: where Esc puts it back.
    from: usize,
    /// Whether it moved far enough to be a drag and not a click.
    pub moved: bool,
}

/// An agent another one's session is carried over.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Over {
    pub agent: String,
    /// The place among its sessions it is let go in.
    pub place: usize,
    /// How far the carried row's top is under that of the agent's first session.
    at: f32,
    /// How long it has been there, in seconds.
    held: f32,
    /// Whether it is taken there: one that is not finished is not.
    pub takes: bool,
}

/// What was clicked in the list this frame, and where the row that is carried is.
#[derive(Default)]
struct Clicked {
    select: Option<String>,
    edit: Option<Agent>,
    lead: bool,
    fresh: bool,
    open: Option<String>,
    delete: Option<String>,
    /// The row a press took hold of.
    held: Option<Drag>,
    /// The place in its list the carried row is over.
    place: Option<usize>,
    /// Whether the row that was let go lies in its place.
    landed: bool,
}

/// A row that lies over the others: carried, or let go and on its way to its place. `lift` (0 to 1) is how
/// far it is above them.
#[derive(Clone, Copy)]
struct Lift {
    carried: bool,
    lift: f32,
}

/// The ground of a row that is carried, over everything the list holds.
fn lifted(p: &mut Painter, row: Rect, radius: f32, lift: f32) {
    if lift <= 0.0 {
        return;
    }
    let t = p.theme;
    let grown = row.inset(-lift);
    let under = Rect::new(grown.x + 4.0, grown.y + 7.0, grown.w - 8.0, grown.h);
    p.shadow(under, fade(t.shadow, (if t.is_light() { 1.8 } else { 1.1 }) * lift), radius, 20.0);
    let ground = if t.is_light() { t.surface } else { t.active };
    p.rect(grown, fade(ground, lift.min(1.0)), radius);
}

/// Where a session's row is in `list` with its top at `y`.
fn session_row(list: Rect, y: f32) -> Rect {
    Rect::new(list.x + INSET + INNER, y, list.w - 2.0 * (INSET + INNER), SESSION_H - 2.0)
}

impl Shell {
    pub(super) fn draw_sidebar(&mut self, p: &mut Painter, ui: &mut Ui, area: Rect, actions: &mut Vec<Action>) {
        let t = p.theme;
        let top = area.y + 2.0;
        p.label("Agents", theme::LABEL, area.x + INSET + 10.0, top + 5.0, t.text_muted);
        let add = Rect::new(area.right() - INSET - 29.0, top, 28.0, 28.0);
        if icon_button(p, ui, add, icon::PLUS, true) {
            self.modal = Some(Modal::Agent(Box::new(AgentForm::new(None))));
        }
        if icon_button(p, ui, Rect::new(add.x - 30.0, top, 28.0, 28.0), icon::SEARCH, true) {
            self.modal = Some(Modal::Spotlight(Box::default()));
        }
        // The app's own things, as icons at the foot.
        let foot = area.bottom() - INSET - 30.0;
        let settings = Rect::new(area.x + INSET, foot, 30.0, 30.0);
        if icon_button(p, ui, settings, icon::SETTINGS, true) {
            self.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::General))));
        }
        if icon_button(p, ui, Rect::new(settings.right() + 2.0, foot, 30.0, 30.0), icon::CHART, true) {
            self.open_stats(actions);
        }
        // Only while it is on: the user sees at a glance that it is, and a click ends it.
        if self.config.streamer {
            let label = p.layout("Streamer mode", theme::TINY, None);
            let w = label.width() + 37.0;
            let chip = Rect::new(area.right() - INSET - 1.0 - w, foot + 2.0, w, 26.0);
            let hovered = ui.hovered(chip);
            let hover = ui.anim(id("streamer-chip"), f32::from(u8::from(hovered)));
            p.bordered(chip, mix(t.hover, t.active, hover), 13.0, 1.0, t.border_strong);
            let ink = mix(t.text_muted, t.text, hover);
            icon::draw(p, icon::EYE_OFF, (chip.x + 15.0, chip.y + 13.0), 13.0, ink);
            p.text(&label, chip.x + 26.0, chip.y + (chip.h - label.height()) * 0.5, ink);
            ui.tip(id("streamer-tip"), chip, || {
                Tip::text(format!("Private things are hidden. Click to show them again ({STREAMER_KEYS})."))
            });
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(chip) {
                    self.toggle_streamer(actions);
                }
            }
        }
        let list = Rect::new(area.x, top + 32.0, area.w, foot - 6.0 - top - 32.0);
        self.draw_agents(p, ui, list, actions);
    }

    /// Whether a row of the sidebar is being carried: nothing else answers the mouse there.
    pub(super) fn dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.moved)
    }

    /// Esc while a row is carried: it goes back to where it was. Returns whether one was.
    pub(super) fn drop_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take_if(|drag| drag.moved) else { return false };
        self.over = None;
        match &drag.held {
            Held::Agent(agent) => self.move_agent(agent, drag.from),
            Held::Session(session) => self.move_session(session, drag.from),
        }
        self.landing = Some(drag.held);
        true
    }

    /// The agents, and under the selected one its sessions.
    fn draw_agents(&mut self, p: &mut Painter, ui: &mut Ui, list: Rect, actions: &mut Vec<Action>) {
        let t = p.theme;
        let carried = self.drag.as_ref().filter(|drag| drag.moved).cloned();
        if carried.is_some() {
            // Carried to an end of the list, what lies past it comes into view.
            let by = past(ui.mouse.1, list.y + SCROLL_EDGE, list.bottom() - SCROLL_EDGE).clamp(-60.0, 60.0);
            if by != 0.0 {
                self.sidebar_scroll.nudge(by * DRAG_SCROLL * ui.dt);
                ui.animating = true;
            }
            ui.cursor = CursorIcon::Grabbing;
        }
        let offset = self.sidebar_scroll.update(ui, ui.hovered(list));
        let clip = p.push_clip(list);
        let top = list.y - offset;
        let mut clicked = Clicked::default();
        let agent_carried = carried.as_ref().is_some_and(|drag| matches!(drag.held, Held::Agent(_)));
        if self.drag.is_none() && self.landing.is_none() {
            self.peeked.clear();
        }
        // The session that is carried, or let go and on its way, with the agent it is of.
        let (carried_session, landing) = match (&carried, &self.landing) {
            (Some(Drag { held: Held::Session(session), grab, .. }), _) => (Some((session.clone(), *grab)), None),
            (_, Some(Held::Session(session))) => (None, Some(session.clone())),
            _ => (None, None),
        };
        let moving = carried_session.as_ref().map(|(session, _)| session).or(landing.as_ref());
        let of = moving.and_then(|moving| self.sessions.iter().find(|session| session.id == *moving));
        let of = of.and_then(|session| self.agents.iter().position(|agent| agent.id == session.agent));

        // How far every agent is open, and how much room its sessions take: one folds as another opens.
        let mut open = Vec::with_capacity(self.agents.len());
        for (index, agent) in self.agents.iter().enumerate() {
            let opens = self.is_shown_open(&agent.id) && !agent_carried;
            let share = ui.spring(id(("agent-open", &agent.id)), f32::from(u8::from(opens)));
            let tall = if share > 0.0 {
                // One that opened for a session that is carried has room for it.
                let guest = carried_session.is_some() && of != Some(index) && self.peeked.contains(&agent.id);
                let rows = self.sessions.iter().filter(|s| s.agent == agent.id && !s.lead).count() + 2;
                let rows = rows + usize::from(guest);
                ui.glide(id(("agent-tall", &agent.id)), rows as f32 * SESSION_H + FOOT)
            } else {
                0.0
            };
            open.push((share, tall));
        }
        // Where every agent is among the others, were they all folded; a carried one is under the mouse.
        let lowest = AGENT_H * self.agents.len().saturating_sub(1) as f32;
        let mut slots = Vec::with_capacity(self.agents.len());
        for (index, agent) in self.agents.iter().enumerate() {
            let key = id(("agent-slot", &agent.id));
            let drag = carried.as_ref().filter(|drag| matches!(&drag.held, Held::Agent(of) if *of == agent.id));
            if let Some(drag) = drag {
                let at = (ui.mouse.1 - drag.grab - top).clamp(-OVERPULL, lowest + OVERPULL);
                ui.hold(key, at);
                clicked.place = Some((at / AGENT_H).round().max(0.0) as usize);
                slots.push(at);
            } else {
                slots.push(ui.glide(key, index as f32 * AGENT_H));
            }
        }
        // What is open above an agent pushes it down: wholly once it is past it, so that two that trade
        // places never jump.
        let room = |(share, tall): (f32, f32)| (tall + theme::GAP) * share;
        let above = |at: usize| -> f32 {
            let mut pushed = 0.0;
            for (other, known) in open.iter().enumerate().filter(|(other, known)| *other != at && known.0 > 0.0) {
                pushed += room(*known) * (0.5 + (slots[at] - slots[other]) / (2.0 * AGENT_H)).clamp(0.0, 1.0);
            }
            pushed
        };
        let tops: Vec<f32> = (0..slots.len()).map(|index| top + slots[index] + above(index)).collect();
        // The row of the session that is carried, or on its way: its top.
        let first = |index: usize| tops[index] + AGENT_H + 2.0 * SESSION_H;
        let mut row: Option<(String, usize, f32, f32)> = None;
        if let (Some((session, grab)), Some(own)) = (&carried_session, of) {
            let end = |index: usize| tops[index] + AGENT_H + room(open[index]);
            let under = (0..tops.len()).find(|index| (tops[*index]..end(*index)).contains(&ui.mouse.1));
            let y = ui.mouse.1 - grab;
            let y = if self.agents.len() > 1 {
                y.clamp(list.y - OVERPULL, (list.bottom() - SESSION_H).max(list.y) + OVERPULL)
            } else {
                // Nowhere to go but its own list.
                let count = self.sessions.iter().filter(|s| s.agent == self.agents[own].id && !s.lead).count();
                let lowest = SESSION_H * count.saturating_sub(1) as f32;
                y.clamp(first(own) - OVERPULL, first(own) + lowest + OVERPULL)
            };
            // Let go of by Esc, it goes home from here.
            ui.hold(id(("session-slot", session)), y - first(own));
            let nth = |index: usize| ((y - first(index)) / SESSION_H).round().max(0.0) as usize;
            if let Some(other) = under.filter(|index| *index != own) {
                let agent = &self.agents[other].id;
                let takes = self.stays(session).is_none();
                let before = self.over.take().filter(|over| over.agent == *agent);
                let held = before.map_or(0.0, |over| over.held + ui.dt);
                let is_open = self.is_shown_open(agent);
                if takes && !is_open {
                    if held >= PEEK {
                        self.peeked.push(agent.clone());
                    }
                    ui.animating = true;
                }
                let count = self.sessions.iter().filter(|s| s.agent == *agent && !s.lead).count();
                let place = if is_open { nth(other).min(count) } else { 0 };
                self.over = Some(Over { agent: agent.clone(), place, at: y - first(other), held, takes });
                if !takes {
                    ui.cursor = CursorIcon::NotAllowed;
                }
            } else {
                self.over = None;
                clicked.place = (under == Some(own)).then(|| nth(own));
            }
            row = Some((session.clone(), own, y, 1.0));
        } else if let (Some(session), Some(own)) = (&landing, of) {
            // In its place among the others; or into the row of an agent that is closed, where it goes.
            let agent = &self.agents[own].id;
            let among = |s: &&SessionSummary| s.agent == *agent && !s.lead;
            let place = self.sessions.iter().filter(among).position(|s| s.id == *session).unwrap_or_default();
            let is_open = self.is_shown_open(agent);
            let into = 0.5 * (AGENT_H - SESSION_H) - AGENT_H - 2.0 * SESSION_H;
            let slot = ui.glide(id(("session-slot", session)), if is_open { place as f32 * SESSION_H } else { into });
            row = Some((session.clone(), own, first(own) + slot, if is_open { 1.0 } else { 0.0 }));
        }
        let mut upper = None;
        for (index, agent) in self.agents.iter().enumerate() {
            let y = tops[index];
            let is = |held: &Held| matches!(held, Held::Agent(of) if *of == agent.id);
            if carried.as_ref().is_some_and(|drag| is(&drag.held)) || self.landing.as_ref().is_some_and(is) {
                upper = Some((index, y));
                continue;
            }
            self.draw_agent(p, ui, (list, y), (index, agent), open[index], None, &mut clicked);
        }
        if let Some((index, y)) = upper {
            let raised = ui.spring(id("lifted-agent"), f32::from(u8::from(agent_carried)));
            clicked.landed |= !agent_carried && raised <= 0.0;
            let look = Some(Lift { carried: agent_carried, lift: raised });
            self.draw_agent(p, ui, (list, y), (index, &self.agents[index]), open[index], look, &mut clicked);
        } else {
            // Whatever was let go is not there any more.
            clicked.landed |= matches!(self.landing, Some(Held::Agent(_)));
        }
        // A session that is carried lies over everything, whichever agent it is over.
        if let Some((moving, own, y, shown)) = row {
            let raised = ui.spring(id("lifted-session"), f32::from(u8::from(landing.is_none())));
            let look = Some(Lift { carried: landing.is_none(), lift: raised });
            let agent = &self.agents[own];
            let lead = self.lead_of(&agent.id).map(|lead| lead.id.as_str());
            let live = landing.is_some() && self.agent.as_deref() == Some(agent.id.as_str());
            if let Some(at) = self.sessions.iter().position(|session| session.id == moving) {
                let among = |s: &&SessionSummary| s.agent == agent.id && !s.lead;
                let index = self.sessions[..at].iter().filter(among).count();
                let from = p.here();
                let place = (session_row(list, y), list);
                self.draw_session(p, ui, place, (index, &self.sessions[at]), (lead, live, look), &mut clicked);
                p.fade_since(from, shown.max(raised));
            }
            clicked.landed |= landing.is_some() && raised <= 0.0;
        } else {
            clicked.landed |= matches!(self.landing, Some(Held::Session(_)));
        }
        // An agent that opens is brought into view with its sessions, as far as they fit.
        let chosen = self.agents.iter().position(|agent| self.agent.as_deref() == Some(agent.id.as_str()));
        if let Some(index) = chosen.filter(|index| (0.001..0.999).contains(&open[*index].0) && !agent_carried) {
            let at = index as f32 * AGENT_H;
            self.sidebar_scroll.reveal(at, at + AGENT_H + open[index].1, list.h);
        }
        let content = AGENT_H * self.agents.len() as f32 + open.iter().map(|known| room(*known)).sum::<f32>();
        self.sidebar_scroll.finish(ui, content, list.h);
        self.sidebar_scroll.bar(p, ui, list, content);
        if content > list.h {
            // The list fades out at its edges rather than being cut.
            if offset > 0.5 {
                p.gradient(Rect::new(list.x, list.y, list.w, 16.0), t.panel, fade(t.panel, 0.0), 0.0);
            }
            p.gradient(Rect::new(list.x, list.bottom() - 16.0, list.w, 16.0), fade(t.panel, 0.0), t.panel, 0.0);
        }
        p.set_clip(clip);
        if clicked.landed {
            self.landing = None;
            // What opened for it folds from the next frame on.
            ui.animating |= !self.peeked.is_empty();
        }
        self.carry(ui, clicked.held.take(), clicked.place, actions);
        self.follow_click(ui, clicked, actions);
    }

    /// Whether the agent `agent` shows its sessions: the one looked at does, and one that opened for a session
    /// held over it.
    fn is_shown_open(&self, agent: &str) -> bool {
        self.agent.as_deref() == Some(agent) || self.peeked.iter().any(|peeked| peeked == agent)
    }

    /// Goes on with the row that is held: a press takes hold of one (`held`), moved far enough it is carried
    /// and the others make room at the `place` it is over, and where it is let go is its place from then on.
    /// Over another agent a session's own place is the one it had, and let go there it is that agent's.
    fn carry(&mut self, ui: &mut Ui, held: Option<Drag>, place: Option<usize>, actions: &mut Vec<Action>) {
        if held.is_some() {
            self.drag = held;
        }
        let Some(mut drag) = self.drag.take() else { return };
        if let Some(place) = place {
            match &drag.held {
                Held::Agent(agent) => self.move_agent(agent, place),
                Held::Session(session) => self.move_session(session, place),
            }
        } else if let (Held::Session(session), Some(_)) = (&drag.held, &self.over) {
            self.move_session(session, drag.from);
        }
        if ui.down {
            drag.moved |= (ui.mouse.1 - ui.press_pos.1).abs() > DRAG_SLACK;
            self.drag = Some(drag);
        } else if drag.moved {
            match (&drag.held, self.over.take()) {
                (Held::Agent(_), _) => self.keep_agent_order(actions),
                (Held::Session(session), Some(over)) => {
                    if over.takes {
                        ui.hold(id(("session-slot", session)), over.at);
                    }
                    self.give_session(session, &over.agent, over.place, actions);
                }
                (Held::Session(_), None) => self.keep_order(actions),
            }
            self.landing = Some(drag.held);
        }
    }

    /// Does what was clicked in the list.
    fn follow_click(&mut self, ui: &Ui, clicked: Clicked, actions: &mut Vec<Action>) {
        // A click that is not on the armed delete button disarms it.
        if ui.released && clicked.delete.is_none() {
            self.confirm_delete = None;
        }
        if let Some(session) = clicked.delete {
            if self.confirm_delete.as_deref() == Some(session.as_str()) {
                self.confirm_delete = None;
                // Changes the armed button named go with it; ones it did not know of are kept.
                let told = self.worktrees.get(&session).is_some_and(|state| state.changes > 0);
                self.delete_session(&session, told, actions);
            } else {
                // What its worktree holds is read, for the button to say.
                self.ask_worktree(&session, actions);
                self.confirm_delete = Some(session);
            }
        } else if let Some(agent) = clicked.edit {
            self.modal = Some(Modal::Agent(Box::new(AgentForm::new(Some(&agent)))));
        } else if let Some(agent) = clicked.select {
            self.select_agent(&agent, actions);
        } else if let Some(session) = clicked.open {
            self.open_session(&session, actions);
        } else if clicked.lead {
            self.open_lead(actions);
        } else if clicked.fresh {
            self.new_session();
        }
    }

    /// The `index`th agent with its row at `y` in `list`, open by `share` (0 to 1) of the `tall` its
    /// sessions take. `look` when it lies over the others.
    #[allow(clippy::too_many_arguments)] // what the list knows of the row, and what comes of it
    fn draw_agent(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        (list, y): (Rect, f32),
        (index, agent): (usize, &Agent),
        (share, tall): (f32, f32),
        look: Option<Lift>,
        clicked: &mut Clicked,
    ) {
        let t = p.theme;
        let row = Rect::new(list.x + INSET, y, list.w - 2.0 * INSET, AGENT_H - 2.0);
        let whole = Rect::new(row.x, row.y, row.w, row.h + (tall + 2.0) * share);
        if whole.bottom() < list.y || whole.y > list.bottom() {
            return;
        }
        if share > 0.0 {
            let from = p.here();
            p.sheet(whole);
            p.fade_since(from, share);
        }
        if let Some(look) = look {
            lifted(p, row, theme::RADIUS, look.lift);
        }
        if row.bottom() >= list.y {
            let hovered = ui.hovered(row) && list.contains(ui.mouse) && !self.dragging();
            let hover = ui.anim(id(("agent", &agent.id)), f32::from(u8::from(hovered)));
            p.rect(row, fade(t.hover, hover * (1.0 - 0.45 * share)), theme::CANVAS_RADIUS);
            // Under a session it would take: a breath of the colour that session goes on in.
            let takes = self.over.as_ref().is_some_and(|over| over.takes && over.agent == agent.id);
            let takes = ui.spring(id(("agent-takes", &agent.id)), f32::from(u8::from(takes)));
            if takes > 0.0 {
                p.rect(row, fade(t.in_color(Self::color_of(agent)).current(), takes), theme::CANVAS_RADIUS);
            }
            let busy = self.threads.values().any(|thread| thread.works() && thread.session.agent == agent.id);
            let mood = if busy { Mood::Thinking } else { Mood::Idle };
            let face = (row.x + MARKS, row.y + row.h * 0.5);
            orb::agent(p, &agent.portrait, face, 32.0, Self::color_of(agent), mood, ui.motion());
            let latest = self.latest_session(&agent.id);
            // Right: how long ago, or an edit button while hovered.
            let pen = Rect::new(row.right() - 30.0, row.y + 6.0, 24.0, 24.0);
            let on_pen = hovered && pen.contains(ui.mouse);
            let right = if hovered {
                let ink = if on_pen { t.text } else { t.text_faint };
                icon::draw(p, icon::PEN, (pen.x + 12.0, pen.y + 12.0), 13.0, ink);
                if on_pen && ui.clicked(pen) {
                    clicked.edit = Some(agent.clone());
                }
                30.0
            } else {
                let age = latest.map(|s| ago(unix_now(), s.updated)).unwrap_or_default();
                let age = p.layout(&age, theme::TINY, None);
                p.text(&age, row.right() - 10.0 - age.width(), row.y + 10.0, t.text_faint);
                age.width() + 14.0
            };
            let mut name = p.layout(&agent.name, theme::LABEL, None);
            name.truncate(p.fonts, row.w - WORDS - 10.0 - right);
            let bright = share.max(takes).max(0.4 + 0.6 * hover).max(look.map_or(0.0, |look| look.lift));
            p.text(&name, row.x + WORDS, row.y + 8.0, mix(t.text_muted, t.text, bright));
            // Under the name: what was said last. Open, its sessions stand under it, so it says what the
            // agent is for; as it does in streamer mode, where what was said is another session's.
            let said = latest.map(|s| s.preview.as_str());
            let said = said.filter(|preview| !preview.is_empty() && !self.config.streamer);
            let idle = if latest.is_none() { "No sessions yet" } else { "" };
            let what = if agent.tagline.is_empty() { said.unwrap_or(idle) } else { &agent.tagline };
            let said = said.unwrap_or(what);
            // One goes before the other comes: two lines over each other are neither.
            let both = [(said, 1.0 - 2.0 * share), (what, 2.0 * share - 1.0)];
            let shown = if said == what { &[(what, 1.0)][..] } else { &both[..] };
            for (words, alpha) in shown.iter().filter(|(_, alpha)| *alpha > 0.0) {
                let mut words = p.layout(words, theme::TINY, None);
                words.truncate(p.fonts, row.w - WORDS - 10.0);
                p.text(&words, row.x + WORDS, row.y + 28.0, fade(t.text_faint, *alpha));
            }
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if !on_pen && ui.pressed {
                    let held = Held::Agent(agent.id.clone());
                    clicked.held = Some(Drag { held, grab: ui.mouse.1 - row.y, from: index, moved: false });
                }
                if !on_pen && ui.clicked(row) {
                    clicked.select = Some(agent.id.clone());
                }
            }
        }
        if share > 0.0 {
            // What is under the row shows as far as the sheet reaches, and comes and goes with it.
            let under = Rect::new(whole.x, row.bottom(), whole.w, (whole.h - row.h).max(0.0));
            let clip = p.push_clip(under);
            let from = p.here();
            // One that folds away no longer answers the mouse.
            let live = share > 0.5 && self.agent.as_deref() == Some(agent.id.as_str()) && !self.dragging();
            self.draw_sessions(p, ui, (list, y + AGENT_H), agent, live, clicked);
            // Under one that was just taken hold of, they are gone before it is over its neighbours.
            p.fade_since(from, if look.is_some() { (2.0 * share - 1.0).max(0.0) } else { share });
            p.set_clip(clip);
        }
    }

    /// The rows under the open `agent`, from `top` down in `list`: its lead, a new session, and its
    /// sessions. They answer the mouse only while `live`.
    fn draw_sessions(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        (list, top): (Rect, f32),
        agent: &Agent,
        live: bool,
        clicked: &mut Clicked,
    ) {
        let t = p.theme;
        let row = |y: f32| session_row(list, y);
        let shows = |row: Rect| row.bottom() >= list.y && row.y <= list.bottom();
        let lead = self.lead_of(&agent.id).map(|lead| lead.id.as_str());
        let sessions: Vec<&SessionSummary> =
            self.sessions.iter().filter(|session| session.agent == agent.id && !session.lead).collect();
        let first = top + 2.0 * SESSION_H;
        // The one that is carried, or on its way, is drawn over the whole list (`Shell::draw_agents`): here is
        // the room it has.
        let carried = self.drag.as_ref().filter(|drag| drag.moved).map(|drag| &drag.held);
        let away = |of: &str| {
            [carried, self.landing.as_ref()]
                .into_iter()
                .flatten()
                .any(|held| matches!(held, Held::Session(id) if id == of))
        };
        let guest = self.over.as_ref().filter(|over| over.takes && over.agent == agent.id).map(|over| over.place);
        // Where the ones in view are.
        let mut slots: Vec<(usize, f32)> = Vec::new();
        for (index, session) in sessions.iter().enumerate() {
            let place = (index + usize::from(guest.is_some_and(|guest| guest <= index))) as f32 * SESSION_H;
            if !away(&session.id) && shows(row(first + place).inset(-AGENT_H)) {
                slots.push((index, ui.glide(id(("session-slot", &session.id)), place)));
            }
        }

        // What stands under the row that is open glides from the one to the other.
        let selected = self.agent.as_deref() == Some(agent.id.as_str());
        let current = self.current.as_deref();
        let on_lead = if lead.is_some() { current == lead } else { self.leading };
        let chosen = if on_lead {
            Some(0.0)
        } else if current.is_none() {
            Some(SESSION_H)
        } else {
            let place = sessions.iter().position(|session| current == Some(session.id.as_str()));
            place.map(|index| (index + 2) as f32 * SESSION_H)
        };
        // One that is carried, or on its way, has it with it.
        if let Some(chosen) = chosen.filter(|_| selected && !current.is_some_and(away)) {
            let at = ui.glide(id(("current-row", &agent.id)), chosen);
            p.rect(row(top + at), t.current(), theme::RADIUS_SM);
        }

        let lead_row = row(top);
        if shows(lead_row) {
            match self.draw_lead_row(p, ui, (lead_row, list), &agent.id, live) {
                Some(LeadRow::Open) => clicked.lead = true,
                Some(LeadRow::Delete(lead)) => clicked.delete = Some(lead),
                None => {}
            }
        }
        let fresh_row = row(top + SESSION_H);
        if shows(fresh_row) {
            let hovered = live && ui.hovered(fresh_row) && list.contains(ui.mouse);
            let open = selected && current.is_none() && !self.leading;
            let hover = ui.anim(id(("new-session", &agent.id)), f32::from(u8::from(hovered)));
            if !open {
                p.rect(fresh_row, fade(t.hover, hover), theme::RADIUS_SM);
            }
            let color = mix(t.text_muted, t.text, if open { 1.0 } else { hover });
            icon::draw(p, icon::PLUS, (fresh_row.x + MARKS - INNER, fresh_row.y + 14.0), 14.0, color);
            p.label("New session", theme::SMALL, fresh_row.x + WORDS - INNER, fresh_row.y + 5.0, color);
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                clicked.fresh |= ui.clicked(fresh_row);
            }
        }

        for (nth, (index, slot)) in slots.iter().enumerate() {
            let session = sessions[*index];
            // One just started comes up as the others make room for it.
            let next = slots.get(nth + 1);
            let alpha = next.map_or(1.0, |(_, next)| ((next - slot) / SESSION_H).clamp(0.0, 1.0));
            let from = p.here();
            self.draw_session(p, ui, (row(first + slot), list), (*index, session), (lead, live, None), clicked);
            p.fade_since(from, alpha);
        }
    }

    /// The `index`th session of the open agent as a row, `look` when it lies over the others.
    fn draw_session(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        (row, list): (Rect, Rect),
        (index, session): (usize, &SessionSummary),
        (lead, live, look): (Option<&str>, bool, Option<Lift>),
        clicked: &mut Clicked,
    ) {
        let t = p.theme;
        let carried = look.is_some_and(|look| look.carried);
        let hovered = live && ui.hovered(row) && list.contains(ui.mouse);
        let hover = ui.anim(id(("session", &session.id)), f32::from(u8::from(hovered || carried)));
        let current = self.current.as_deref() == Some(session.id.as_str());
        if let Some(look) = look {
            if current {
                p.rect(row, t.current(), theme::RADIUS_SM);
            }
            lifted(p, row, theme::RADIUS_SM, look.lift);
            if current {
                p.rect(row.inset(-look.lift), fade(t.accent, 0.14 * look.lift), theme::RADIUS_SM);
            }
        } else if !current {
            p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
        }
        let confirming = self.confirm_delete.as_deref() == Some(session.id.as_str());
        let thread = self.threads.get(&session.id);
        let working = thread.is_some_and(Thread::works);
        // A command runs in the background between its turns: a still dot, as that may take all day.
        let waiting = !working && thread.is_some_and(Thread::at_work);
        // Under the face: a pulse while it works, a dot while it waits. One the lead steers has its mark
        // there, which pulses as the dot does.
        let steered = session.led.as_ref().is_some_and(|by| !by.held && lead == Some(by.by.as_str()));
        let middle = (row.x + MARKS - INNER, row.y + 14.0);
        // Over another agent it covers that one's name: it wears its face and colour, to say who takes it.
        let to = self.over.as_ref().filter(|over| carried && over.takes);
        if let Some(to) = to.and_then(|over| self.agents.iter().find(|agent| agent.id == over.agent)) {
            let color = Self::color_of(to);
            let worn = ui.arrive(id(("session-goes-to", &to.id)));
            let ground = row.inset(-look.map_or(0.0, |look| look.lift));
            p.rect(ground, fade(mix(t.surface, t.in_color(color).accent, 0.22), worn), theme::RADIUS_SM);
            let from = p.here();
            orb::agent(p, &to.portrait, middle, 12.0 + 8.0 * worn, color, Mood::Idle, None);
            p.fade_since(from, worn);
        }
        let pulse = ui.motion().map_or(1.0, |time| 0.5 + 0.5 * (time * 4.0).sin());
        let dot = Rect::new(middle.0 - 3.5, middle.1 - 3.5, 7.0, 7.0);
        if steered {
            let ink = if working { fade(t.mark, 0.45 + 0.55 * pulse) } else { fade(t.text_faint, 0.8) };
            icon::draw(p, icon::LEAD, middle, 12.0, ink);
        } else if working {
            p.rect(dot, fade(t.mark, 0.4 + 0.6 * pulse), 3.5);
        } else if waiting {
            p.rect(dot, fade(t.mark, 0.4), 3.5);
        }
        // Right: a delete button while hovered.
        let mut on_control = false;
        let right = if (hovered && !carried) || confirming {
            let bin = Rect::new(row.right() - 26.0, row.y + 3.0, 22.0, 22.0);
            on_control = hovered && bin.contains(ui.mouse);
            let color = if confirming {
                t.danger
            } else if on_control {
                t.text
            } else {
                t.text_faint
            };
            icon::draw(p, icon::TRASH, (bin.x + 11.0, bin.y + 11.0), 13.0, color);
            if on_control && ui.clicked(bin) {
                clicked.delete = Some(session.id.clone());
            }
            30.0
        } else {
            10.0
        };
        // Armed, it says what goes: with a worktree, its uncommitted changes too.
        let warning = if confirming { self.delete_warning(&session.id) } else { String::new() };
        let title = if confirming {
            warning.as_str()
        } else if session.title.is_empty() {
            "New session"
        } else {
            session.title.as_str()
        };
        // A fork has the title of the session it came from: a mark tells the two apart.
        let forked = session.forked && !confirming;
        let left = row.x + WORDS - INNER + if forked { 17.0 } else { 0.0 };
        let mut title = p.layout(title, theme::SMALL, None);
        title.truncate(p.fonts, row.right() - left - right);
        let color = if confirming { t.danger } else { mix(t.text_muted, t.text, if current { 1.0 } else { hover }) };
        if forked {
            icon::draw(p, icon::FORK, (left - 11.0, row.y + row.h * 0.5), 12.0, mix(t.text_faint, color, 0.35));
        }
        let at = (left, row.y + (row.h - title.height()) * 0.5);
        // What else the user works on is theirs to show: by pointing at it, or opening it.
        let shows = current || hovered || carried || confirming || session.title.is_empty();
        if self.config.streamer && !shows {
            veiled(p, &title, at, color);
        } else {
            p.text(&title, at.0, at.1, color);
        }
        if hovered && !carried {
            ui.cursor = CursorIcon::Pointer;
            if !on_control && ui.pressed {
                let held = Held::Session(session.id.clone());
                clicked.held = Some(Drag { held, grab: ui.mouse.1 - row.y, from: index, moved: false });
            }
            if !on_control && ui.clicked(row) {
                clicked.open = Some(session.id.clone());
            }
        }
    }
}
