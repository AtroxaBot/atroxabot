//! Messages the user sends while the agent works. Each waits above the
//! message box until the agent takes it in, which it does at its next step:
//! the app hands it over while the agent's tools run, and the agent reads it
//! as soon as they are done (Claude Code queues it itself; the API engine
//! takes it from its `Control`). What is left when the turn ends is sent as
//! the next message. "Send now" stops the step in progress so the agent reads
//! it at once, with everything it did so far (Antigravity and Grok take it into the
//! running turn without being stopped); Stop puts what waits back in the
//! message box. Until the agent has read it a message can be edited or removed,
//! also with the up arrow in an empty message box: one that was handed over is
//! asked for back first ([`Back`]), which Claude Code and the API engine can do.

use atroxabot_core::{ConnectionKind, FollowUp, INTERRUPTING, Sender};

use super::widgets::{self, tray_button};
use super::{Outgoing, Shell};
use crate::app::Action;
use crate::paint::{Painter, Rect, fade};
use crate::theme;
use crate::ui::{Ui, icon, icon_button, id};

/// Height of a waiting message's row.
const ROW: f32 = 34.0;
/// Most waiting messages shown at once; the rest are counted.
const SHOWN: usize = 4;

/// A message the user sent while the agent worked, until it is taken in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Waiting {
    /// The message, with the id the engine reports it by.
    pub message: FollowUp,
    /// Handed to the agent, which reads it at its next step.
    pub sent: bool,
    /// Whether the user wants it back from there.
    pub back: Back,
}

/// How it stands with taking back a message the agent was handed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Back {
    /// Nobody asked.
    #[default]
    Unasked,
    /// The engine is asked for it: to edit, or to be gone.
    Asked {
        /// It goes to the message box, not away.
        edit: bool,
    },
    /// The engine has read it, or is about to.
    Refused,
}

/// Whether `text` is a command (`/compact`), which runs as a turn of its own.
pub(super) fn is_command(text: &str) -> bool {
    text.trim_start().starts_with('/')
}

impl Waiting {
    /// `message`, which the agent was not handed yet.
    pub(super) fn new(message: FollowUp) -> Self {
        Self { message, sent: false, back: Back::default() }
    }

    /// The turn it was handed to is over and did not read it: it waits as before.
    pub(super) fn unsend(&mut self) {
        (self.sent, self.back) = (false, Back::default());
    }

    /// Whether it goes alone, as a turn of its own: a command, which only the user gives.
    fn alone(&self) -> bool {
        self.message.by.is_user() && is_command(&self.message.text)
    }
}

/// Hands the agent of `session` every message that waits and is not a command: only the user's, where its
/// turn runs on a provider that is `hands_on`.
fn hand(follow_ups: &mut [Waiting], session: &str, hands_on: bool, actions: &mut Vec<Action>) {
    let goes = |w: &&mut Waiting| !w.sent && !w.alone() && (w.message.by.is_user() || !hands_on);
    for waiting in follow_ups.iter_mut().filter(goes) {
        waiting.sent = true;
        actions.push(Action::FollowUp { session: session.to_owned(), message: Box::new(waiting.message.clone()) });
    }
}

/// What a row does when clicked.
enum Pick {
    Now,
    Edit(String),
    Remove(String),
}

impl Shell {
    /// Puts a message the user sent while the agent works in line; it goes
    /// over at once if the agent's tools are running.
    pub(super) fn follow_up(&mut self, session: &str, text: &str, files: Vec<String>, actions: &mut Vec<Action>) {
        self.follow_up_by(session, Sender::User, text, files, actions);
    }

    /// The same for a message of `by`'s, the user or the lead that steers the session.
    pub(super) fn follow_up_by(
        &mut self,
        session: &str,
        by: Sender,
        text: &str,
        files: Vec<String>,
        actions: &mut Vec<Action>,
    ) {
        let Some(thread) = self.threads.get_mut(session) else { return };
        let message = FollowUp { id: atroxabot_core::new_id(), text: text.to_owned(), files, by };
        thread.follow_ups.push(Waiting::new(message));
        self.hand_over(session, actions);
    }

    /// Hands the agent what waits while its tools run, so that it reads it
    /// as soon as they are done. Commands wait for the turn to end.
    pub(super) fn hand_over(&mut self, session: &str, actions: &mut Vec<Action>) {
        let hands_on = self.threads.get(session).is_some_and(|thread| self.hands_on(&thread.sent_on));
        let Some(thread) = self.threads.get_mut(session) else { return };
        if thread.busy && !thread.stopping && thread.tools_running() {
            hand(&mut thread.follow_ups, session, hands_on, actions);
        }
    }

    /// "Send now": the step in progress stops and the agent reads what
    /// waits right away, keeping what it did so far.
    pub(super) fn hurry(&mut self, session: &str, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session) else { return };
        if !thread.busy {
            self.send_follow_ups(session, false, actions);
            return;
        }
        if thread.stopping {
            return;
        }
        let on = self.config.connection(&thread.sent_on).map(|connection| connection.kind);
        // Antigravity and Grok take a message into the turn that runs at once, whatever they are doing, and
        // leave alone what the turn started: stopping it for the message would end its commands and agents.
        let hands_on = on.is_some_and(ConnectionKind::is_hands_on);
        let waits = |waiting: &Waiting| !waiting.alone() && (waiting.message.by.is_user() || !hands_on);
        if on.is_some_and(ConnectionKind::is_acp) && thread.follow_ups.iter().any(waits) {
            hand(&mut thread.follow_ups, session, hands_on, actions);
            return;
        }
        // Claude Code keeps what it is handed and answers it after the stop. Codex would drop it with the turn
        // it was put into: there it goes as the next message instead, once the turn has stopped.
        if !matches!(on, Some(ConnectionKind::Codex | ConnectionKind::Antigravity | ConnectionKind::Grok)) {
            hand(&mut thread.follow_ups, session, hands_on, actions);
        }
        (thread.hurry, thread.stopping) = (true, true);
        "Stopping to read your message…".clone_into(&mut thread.status);
        actions.push(Action::Interrupt(session.to_owned()));
    }

    /// Sends what waits in `session` as one message, now that its agent is
    /// free: up to the first command or the first of another sender, or that command alone. `interrupted`
    /// when the agent was stopped for it. What cannot go yet stays in line.
    pub(super) fn send_follow_ups(&mut self, session: &str, interrupted: bool, actions: &mut Vec<Action>) {
        let hands_on = self.agent_of(session).is_some_and(|agent| self.hands_on(&agent.connection));
        let Some(thread) = self.threads.get_mut(session).filter(|thread| !thread.busy) else { return };
        // Moved to where only the user writes, it is never sent what another wrote: that goes, or it would
        // stand before what the user sends.
        thread.follow_ups.retain(|waiting| waiting.message.by.is_user() || !hands_on);
        let Some(first) = thread.follow_ups.first() else { return };
        let by = first.message.by;
        let count = if first.alone() {
            1
        } else {
            thread.follow_ups.iter().take_while(|w| !w.alone() && w.message.by == by).count()
        };
        let going: Vec<Waiting> = thread.follow_ups.drain(..count).collect();
        let text = going.iter().map(|w| w.message.text.trim()).filter(|text| !text.is_empty()).collect::<Vec<_>>();
        let files: Vec<String> = going.iter().flat_map(|w| w.message.files.iter().cloned()).collect();
        let note = if by == Sender::Lead { atroxabot_core::lead::FROM_LEAD } else { "" };
        let out = Outgoing { text: &text.join("\n\n"), files: &files, by, note, spoken: false, interrupted };
        if !self.dispatch(session, &out, actions)
            && let Some(thread) = self.threads.get_mut(session)
        {
            // Not sent (a notice says why): it waits again, first in line.
            let unsent = going.into_iter().map(|w| Waiting::new(w.message));
            thread.follow_ups.splice(0..0, unsent);
        }
    }

    /// The note before a message the agent was stopped for: an API agent is
    /// told; Claude Code marks the interruption itself.
    pub(super) fn interrupting_note(kind: ConnectionKind, text: &str) -> &'static str {
        if kind == ConnectionKind::ClaudeAgent || is_command(text) { "" } else { INTERRUPTING }
    }

    /// Puts what waits in `session` back in the message box, before
    /// whatever is being written there: the user stopped the agent.
    pub(super) fn restore_follow_ups(&mut self, session: &str) {
        if self.current.as_deref() != Some(session) {
            return;
        }
        self.show_draft();
        let Some(thread) = self.threads.get_mut(session) else { return };
        let waiting = std::mem::take(&mut thread.follow_ups);
        for waiting in waiting.into_iter().rev() {
            self.composer.restore(&waiting.message.text, waiting.message.files);
        }
    }

    /// Whether the turn of `session` can be asked for a message back that it was handed. Codex, Antigravity
    /// and Grok put one into the turn at once.
    fn gives_back(&self, session: &str) -> bool {
        let Some(thread) = self.threads.get(session).filter(|thread| thread.busy && !thread.stopping) else {
            return false;
        };
        let on = self.config.connection(&thread.sent_on).map(|connection| connection.kind);
        matches!(on, Some(ConnectionKind::ClaudeAgent | ConnectionKind::ClaudeApi | ConnectionKind::OpenAi))
    }

    /// Takes the waiting message `id` of `session` out of line: into the message box to `edit`, or away. One
    /// the agent was handed is asked for first, and goes once it is back ([`Shell::returned`]).
    fn withdraw(&mut self, session: &str, id: &str, edit: bool, actions: &mut Vec<Action>) {
        let gives_back = self.gives_back(session);
        let Some(thread) = self.threads.get_mut(session) else { return };
        let Some(at) = thread.follow_ups.iter().position(|waiting| waiting.message.id == id) else { return };
        let waiting = &mut thread.follow_ups[at];
        if !waiting.sent {
            let FollowUp { text, files, .. } = thread.follow_ups.remove(at).message;
            if edit {
                self.composer.give_back(session, &text, files);
            }
        } else if gives_back && waiting.back == Back::Unasked {
            waiting.back = Back::Asked { edit };
            actions.push(Action::TakeBack { session: session.to_owned(), id: id.to_owned() });
        }
    }

    /// The up arrow in an empty message box: the last message of the user's that waits comes back to be
    /// edited. Returns whether there is one that can, or that is on its way back.
    pub(super) fn recall_waiting(&mut self, actions: &mut Vec<Action>) -> bool {
        let Some(session) = self.current.clone().filter(|_| self.composer.is_blank()) else { return false };
        let gives_back = self.gives_back(&session);
        let Some(thread) = self.threads.get(&session) else { return false };
        let can = |waiting: &&Waiting| {
            waiting.message.by.is_user() && (!waiting.sent || (gives_back && waiting.back != Back::Refused))
        };
        let Some(id) = thread.follow_ups.iter().rev().find(can).map(|waiting| waiting.message.id.clone()) else {
            return false;
        };
        self.withdraw(&session, &id, true, actions);
        true
    }

    /// The engine of `session` answered whether the message `id` is `back`.
    pub(super) fn returned(&mut self, session: &str, id: &str, back: bool, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session) else { return };
        let asked = |waiting: &Waiting| waiting.message.id == id && matches!(waiting.back, Back::Asked { .. });
        // Gone from the line when its turn ended meanwhile: the user has it already.
        let Some(at) = thread.follow_ups.iter().position(asked) else { return };
        if !back {
            thread.follow_ups[at].back = Back::Refused;
            return;
        }
        let waiting = thread.follow_ups.remove(at);
        // The turn that was to answer it never comes.
        let idle = thread.due == 1;
        thread.due = thread.due.saturating_sub(1);
        if idle {
            thread.end_turn(None);
        }
        self.hand_back(session, vec![waiting]);
        if idle {
            self.send_follow_ups(session, false, actions);
        }
    }

    /// Puts those of `waiting` the user asked for to edit in the message box of `session`.
    pub(super) fn hand_back(&mut self, session: &str, waiting: Vec<Waiting>) {
        for Waiting { message, back, .. } in waiting.into_iter().rev() {
            if back == (Back::Asked { edit: true }) {
                self.composer.give_back(session, &message.text, message.files);
            }
        }
    }

    /// The open session's waiting messages, as rows from `bottom` up, in
    /// the column at `x`, `width` wide. Returns where they begin.
    pub(super) fn draw_queue(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, bottom, width): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let Some(session) = self.current.clone() else { return bottom };
        let gives_back = self.gives_back(&session);
        let Some(thread) = self.threads.get(&session).filter(|thread| !thread.follow_ups.is_empty()) else {
            return bottom;
        };
        let shown = thread.follow_ups.len().min(SHOWN);
        let more = thread.follow_ups.len() - shown;
        let extra = if more > 0 { 22.0 } else { 0.0 };
        let tray = Rect::new(
            x + 12.0,
            bottom - shown as f32 * ROW - extra - 8.0,
            width - 24.0,
            shown as f32 * ROW + extra + 8.0,
        );
        widgets::tray(p, tray);
        let mut pick = None;
        for (index, waiting) in thread.follow_ups.iter().take(SHOWN).enumerate() {
            let row = Rect::new(tray.x, tray.y + 4.0 + index as f32 * ROW, tray.w, ROW);
            let mid = row.y + row.h * 0.5;
            let appear = ui.appear(id(("waiting", &waiting.message.id)));
            // What the lead wrote is the lead's: marked as in the conversation, and not the user's to edit.
            let users = waiting.message.by.is_user();
            let glyph = match (users, waiting.sent) {
                (false, _) => icon::LEAD,
                (true, true) => icon::CHECK,
                (true, false) => icon::HISTORY,
            };
            icon::draw(p, glyph, (row.x + 18.0, mid), 13.0, fade(t.text_faint, appear));
            // Its controls at the right, in the same places on every row: what was handed over can
            // only be hurried, where it cannot be asked for back.
            let mut right = row.right() - 8.0;
            for (glyph, what) in [(icon::X, Pick::Remove as fn(String) -> Pick), (icon::PEN, Pick::Edit)] {
                right -= 26.0;
                let offered = if waiting.sent {
                    users && gives_back && waiting.back == Back::Unasked
                } else {
                    users || glyph == icon::X
                };
                if offered && icon_button(p, ui, Rect::new(right, mid - 13.0, 26.0, 26.0), glyph, true) {
                    pick = Some(what(waiting.message.id.clone()));
                }
            }
            let key = id(("send-now", &waiting.message.id));
            let (now, clicked) = tray_button(p, ui, "Send now", (right - 4.0, mid), t.text_faint, key);
            if clicked {
                pick = Some(Pick::Now);
            }
            let first_line = waiting.message.text.lines().find(|line| !line.trim().is_empty()).unwrap_or_default();
            let files = waiting.message.files.len();
            let words = match (first_line.trim(), files) {
                ("", 1) => "1 file".to_owned(),
                ("", n) => format!("{n} files"),
                (line, _) => line.to_owned(),
            };
            let mut words = p.layout(&words, theme::SMALL, None);
            words.truncate(p.fonts, now - row.x - 44.0);
            p.text(&words, row.x + 34.0, mid - words.height() * 0.5, fade(t.text_muted, appear));
        }
        if more > 0 {
            let line = if more == 1 { "1 more waits".to_owned() } else { format!("{more} more wait") };
            p.label(&line, theme::TINY, tray.x + 34.0, tray.bottom() - 24.0, t.text_faint);
        }
        match pick {
            Some(Pick::Now) => self.hurry(&session, actions),
            Some(Pick::Edit(id)) => self.withdraw(&session, &id, true, actions),
            Some(Pick::Remove(id)) => self.withdraw(&session, &id, false, actions),
            None => {}
        }
        tray.y - 8.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_wait_for_their_own_turn() {
        assert!(is_command("/compact") && is_command("  /clear"));
        assert!(!is_command("Also check /etc/hosts") && !is_command(""));
        assert_eq!(Shell::interrupting_note(ConnectionKind::ClaudeAgent, "Stop"), "");
        assert_eq!(Shell::interrupting_note(ConnectionKind::OpenAi, "/compact"), "");
        assert_eq!(Shell::interrupting_note(ConnectionKind::OpenAi, "Stop"), INTERRUPTING);
    }
}
