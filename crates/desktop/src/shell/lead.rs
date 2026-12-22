//! The agent's lead at work: the session the user talks to, which gets the work done through the
//! agent's other sessions. The words of it, and the rules it is held to, are `atroxabot_core::lead`'s;
//! what is here does what its tools ask, tells it what happens to its sessions, and brings to the user
//! what is theirs to decide.
//!
//! * A call of the lead's tools comes as [`AgentEvent::Host`](atroxabot_core::AgentEvent::Host) and is
//!   answered at once ([`Shell::lead_call`]); what needs the disk is read on a thread of its own.
//! * What the user has to say yes to waits on a card in the **lead's** conversation ([`Card`]): starting
//!   sessions, having one of the user's, and a request the lead left to them. A request passed on is still
//!   its session's own: whoever answers it first, there or here, has answered it.
//! * News of a session ([`Shell::report`]) waits on the lead's desk ([`Desk`]) and wakes the lead once
//!   it is free, all of it as one message. What the lead need not act on waits for the next thing it is
//!   told. Nothing wakes it while a usage limit holds it, after the user stopped it (until they write to
//!   it, or let it go on), or more than [`WAKES`] times in a row without a word of the user's.
//! * At most so many of its sessions are at work at once as the settings say ([`Shell::room`]). What the
//!   lead says to one that finds no room is kept with the session ([`Led::waiting`]) and goes when another
//!   is done ([`Shell::pump`]). Nothing starts by itself because the app was opened.

#![allow(clippy::similar_names, reason = "a lead, the sessions it led and who held them are this module's words")]

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use atroxabot_core::lead::{self, Brief, Call, Hold, Listed, Look, News, Place, Settled, What};
use atroxabot_core::{
    Agent, Ask, Autonomy, Connection, Entry, FollowUp, Lead, Led, Sender, Session, SessionSummary, Verdict, notes,
    unix_now,
};

use super::menu::effort_label;
use super::queue::Waiting;
use super::thread::Thread;
use super::{Outgoing, Shell, ago, folder_label, last_words, question, until};
use crate::app::Action;
use crate::notice::Kind;

/// How many of a lead's sessions are at work at once, unless the settings say.
const AT_ONCE: u32 = 3;
/// The most the settings offer.
pub(super) const MOST_AT_ONCE: u32 = 8;
/// How often in a row news wakes a lead without the user writing to it.
const WAKES: u32 = 60;
/// Most sessions that wait for the user's go-ahead at once.
const ASKED_MOST: usize = 12;

/// Something of the lead's the user has to say yes or no to.
#[derive(Debug, Clone)]
pub(super) enum Card {
    /// A session to start, as it will be.
    Start(Arc<Session>),
    /// To have a session of the user's, and what for.
    Access { session: String, why: String },
    /// A request of a session's that is left to the user, and what the lead said of it. `heard` is how
    /// much the user had written to the lead by then: once they wrote more, the lead may have their answer.
    Passed { session: String, ask: String, said: String, heard: usize },
}

/// What goes on between a session and the ones it leads, or is led by. It lives as long as the app does:
/// what must outlive that is the session's own ([`Session::led`]).
#[derive(Debug, Default)]
pub(super) struct Desk {
    /// A lead's: what it was not told yet, oldest first.
    pub news: Vec<News>,
    /// A lead's: what waits for the user, oldest first.
    pub cards: Vec<Card>,
    /// A lead's: the user stopped it, so news waits until they write to it or let it go on.
    pub halted: bool,
    /// A lead's: how often news woke it since the user last wrote to it.
    pub wakes: u32,
    /// A led session's: what waits for it goes as soon as its messages are read.
    pub due: bool,
    /// A led session's: the lead stopped the turn that runs, which is no news to it.
    pub stopped_by_lead: bool,
    /// A led session's: what the lead has it think with, once its messages are read.
    pub choice: Option<Box<Agent>>,
}

impl Desk {
    /// The requests its lead left to the user: whose each is, and its id. An engine's ids are its own, so a
    /// request of another session's may have the same.
    pub fn left_to_user(&self) -> Vec<(String, String)> {
        let passed = |card: &Card| match card {
            Card::Passed { session, ask, .. } => Some((session.clone(), ask.clone())),
            _ => None,
        };
        self.cards.iter().filter_map(passed).collect()
    }

    /// Whether something here waits: the session's messages stay in memory for it.
    pub fn waits(&self) -> bool {
        self.due || self.choice.is_some() || !self.news.is_empty() || !self.cards.is_empty()
    }

    /// Whether the session stays in memory for what is here: what waits, and that a lead was stopped or
    /// how often it was woken, which would be forgotten with it.
    pub fn is_kept(&self) -> bool {
        self.waits() || self.halted || self.wakes > 0
    }
}

/// How a session stands, as the marks and cards of the lead's page show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stand {
    /// At work.
    Working,
    /// It asks, and the lead sees to it.
    Asks,
    /// It asks, and only the user answers.
    AsksUser,
    /// It waits for room, or for a usage limit to lift.
    Waits,
    /// Its last turn failed.
    Failed,
    /// Nothing runs in it.
    Quiet,
}

/// A session as the lead's page shows it.
#[derive(Debug, Clone)]
pub(super) struct Worker {
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: String,
    /// How it stands.
    pub stand: Stand,
    /// That in words: what it is doing, or what it said last.
    pub words: String,
    /// The provider it thinks through, where that is still there.
    pub provider: Option<Connection>,
    /// The model it thinks with, as the user knows it; empty while that is not known.
    pub model: String,
    /// The folder it works in, in a word.
    pub place: String,
    /// Whether it works there on a branch of its own.
    pub apart: bool,
}

/// What the page of the open session asks of the user, before anything they may write.
#[derive(Debug, Clone)]
pub(super) enum Facing {
    /// A request: of the open session's own, or of one its lead left to the user.
    Ask {
        /// The session that asks.
        session: String,
        /// The request.
        ask: Box<Ask>,
        /// For one passed on: the title of its session, and what the lead said of it.
        passed: Option<(String, String)>,
    },
    /// The lead asks for sessions of the user's: each, and what for.
    Access(Vec<(String, String)>),
    /// The lead wants to start these.
    Start(Vec<Arc<Session>>),
}

/// `led` with `words` after what waits there already.
fn add_waiting(led: &mut Led, words: &str) {
    if !led.waiting.is_empty() {
        led.waiting.push_str("\n\n");
    }
    led.waiting.push_str(words);
}

/// How many messages the user wrote in `session`.
fn heard(session: &Session) -> usize {
    let users = |entry: &&Entry| matches!(entry, Entry::User { by: Sender::User, .. });
    session.entries.iter().filter(users).count()
}

/// Whether `what` is something the lead has to see to now. The rest waits for the next thing it is told.
fn wakes(what: &What) -> bool {
    !matches!(what, What::Stopped | What::TakenOver | What::Deleted | What::Moved)
}

/// Whether `card` is the request `ask` of `session`, left to the user.
fn is_passed(card: &Card, session: &str, ask: &str) -> bool {
    matches!(card, Card::Passed { session: of, ask: passed, .. } if of == session && passed == ask)
}

/// Whether `news` is that `session` asks for `ask`.
fn tells_of(news: &News, session: &str, ask: &str) -> bool {
    news.id == session && matches!(&news.what, What::Asks(told) if told.id == ask)
}

/// Whether something the lead `lead` said waits for `known` to have room.
pub(super) fn in_line(known: &SessionSummary, lead: &str) -> bool {
    known.led.as_ref().is_some_and(|led| led.by == lead && !led.held && !led.waiting.is_empty())
}

impl Shell {
    /// The session that is the lead of the agent `agent`, if it has one.
    pub(super) fn lead_of(&self, agent: &str) -> Option<&SessionSummary> {
        self.sessions.iter().find(|known| known.lead && known.agent == agent)
    }

    /// Whether the open page is the lead's: its session, or the empty page of one yet to begin.
    pub(super) fn on_lead(&self) -> bool {
        self.thread().map_or(self.leading, |thread| thread.session.lead.is_some())
    }

    /// Opens the lead of the selected agent: its session, or the page its first message begins it on.
    pub(super) fn open_lead(&mut self, actions: &mut Vec<Action>) {
        let known = self.agent.as_deref().and_then(|agent| self.lead_of(agent)).map(|lead| lead.id.clone());
        if let Some(lead) = known {
            self.open_session(&lead, actions);
            return;
        }
        self.new_session();
        self.leading = true;
    }

    /// The folders the user works in with `agent`, the last used first: those of its sessions, its own, and
    /// those they chose last with any agent.
    pub(super) fn folders_of(&self, agent: &Agent) -> Vec<String> {
        let mut sessions: Vec<&SessionSummary> = self.sessions.iter().filter(|one| one.agent == agent.id).collect();
        sessions.sort_by_key(|known| std::cmp::Reverse(known.updated));
        let used = sessions.into_iter().map(|known| known.folder.as_str());
        let all = used.chain([agent.workdir.as_str()]).chain(self.config.recent_folders.iter().map(String::as_str));
        let mut seen = HashSet::new();
        all.filter(|folder| !folder.trim().is_empty() && seen.insert(notes::key(folder))).map(str::to_owned).collect()
    }

    /// The lead that has `session`, and whether the user holds it for now. A mark whose lead is gone is
    /// none: the session is the user's.
    pub(super) fn led(&self, session: &str) -> Option<(&str, bool)> {
        let known = self.sessions.iter().find(|known| known.id == session)?;
        let led = known.led.as_ref()?;
        let lead = self.sessions.iter().find(|lead| lead.lead && lead.id == led.by && lead.agent == known.agent)?;
        Some((lead.id.as_str(), led.held))
    }

    /// The lead that steers `session` now: it has it, and the user does not hold it.
    pub(super) fn steered(&self, session: &str) -> Option<String> {
        self.led(session).filter(|(_, held)| !held).map(|(lead, _)| lead.to_owned())
    }

    /// Whether the lead `lead` can see to its sessions now. While it cannot, what they ask is the user's.
    fn lead_can(&self, lead: &str) -> bool {
        let Some(known) = self.sessions.iter().find(|known| known.id == lead) else { return false };
        // What the user sent it and it never read (its process ended) goes before any news.
        let free = |thread: &Thread| {
            let desk = &thread.desk;
            let unread = !thread.busy && !thread.follow_ups.is_empty();
            !desk.halted && desk.wakes < WAKES && thread.resume.is_none() && !unread
        };
        self.threads.get(lead).is_none_or(free) && self.runs_unasked(known)
    }

    /// Whether a message that is not the user's can go to `known`: its provider takes one, and nothing is
    /// known to keep it from answering.
    fn runs_unasked(&self, known: &SessionSummary) -> bool {
        let agent = self.thinker(known);
        agent.is_some_and(|agent| !self.hands_on(&agent.connection) && self.held_up(&agent).is_none())
    }

    /// How many sessions of a lead may be at work at once.
    pub(super) fn at_once(&self) -> u32 {
        self.config.lead_at_once.unwrap_or(AT_ONCE).clamp(1, MOST_AT_ONCE)
    }

    /// The sessions in memory that the lead `lead` steers.
    fn steered_by<'a>(&'a self, lead: &'a str) -> impl Iterator<Item = &'a Thread> {
        let is = move |led: &Led| led.by == lead && !led.held;
        self.threads.values().filter(move |thread| thread.session.led.as_ref().is_some_and(is))
    }

    /// How many more of the lead's sessions may be put to work now.
    fn room(&self, lead: &str) -> usize {
        let busy = self.steered_by(lead).filter(|thread| thread.busy || thread.desk.due).count();
        (self.at_once() as usize).saturating_sub(busy)
    }

    /// Whether the lead `lead` waits for something: a session of its own at work or in line, or the
    /// user's answer. A turn of its own that ends meanwhile is no news.
    pub(super) fn lead_waits(&self, lead: &str) -> bool {
        self.threads.get(lead).is_some_and(|thread| thread.desk.cards.iter().any(|card| self.still_waits(card)))
            || self.steered_by(lead).any(|thread| thread.busy)
            || self.sessions.iter().any(|known| in_line(known, lead))
    }

    /// Has the messages of `session` read, unless they are in memory or being read.
    pub(super) fn remember(&mut self, session: &str, actions: &mut Vec<Action>) {
        if self.threads.contains_key(session) {
            return;
        }
        let known = self.sessions.iter().find(|known| known.id == session).cloned();
        let known = known.unwrap_or_else(|| SessionSummary { id: session.to_owned(), ..SessionSummary::default() });
        self.threads.insert(session.to_owned(), Thread::loading(&known));
        actions.push(Action::LoadSession(session.to_owned()));
    }

    /// Changes how the lead has `session`. One whose messages are still being read shows it at once, and
    /// is saved with it when they are in (`Shell::session_loaded`).
    fn mark(&mut self, session: &str, actions: &mut Vec<Action>, change: impl FnOnce(&mut Option<Led>)) {
        self.remember(session, actions);
        let Some(thread) = self.threads.get_mut(session) else { return };
        let before = thread.session.led.clone();
        change(&mut thread.session.led);
        if thread.session.led == before {
            return;
        }
        if let Some(known) = self.sessions.iter_mut().find(|known| known.id == session) {
            known.led.clone_from(&thread.session.led);
        }
        if thread.loaded {
            actions.push(Action::SaveSession(Box::new(thread.session.clone())));
        }
    }

    /// The messages of `session` are in: what waited for them goes on.
    pub(super) fn lead_loaded(&mut self, session: &str, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session) else { return };
        if let Some(choice) = thread.desk.choice.take() {
            self.think_with(session, &choice, actions);
        }
        let Some(thread) = self.threads.get_mut(session) else { return };
        if std::mem::take(&mut thread.desk.due)
            && let Some(lead) = self.steered(session)
        {
            self.send_waiting(&lead, session, actions);
        }
        self.wake(session, actions);
    }

    // What the lead asks for.

    /// Does what the lead `lead` asks with the call `id` of its tool `name`, and answers it.
    pub(super) fn lead_call(&mut self, lead: &str, id: String, name: &str, input: &str, actions: &mut Vec<Action>) {
        let is_one = self.threads.get(lead).is_some_and(|thread| thread.session.lead.is_some());
        let asked = if is_one { lead::call(name, input) } else { Err("only the lead has these tools".to_owned()) };
        let meant = asked.and_then(|mut call| {
            if let Some(session) = call.session_mut() {
                *session = self.named_session(lead, session)?;
            }
            Ok(call)
        });
        let verdict = match meant.and_then(|call| self.do_call(lead, &id, call, actions)) {
            // The answer comes when it was read.
            Ok(None) => return,
            Ok(Some(said)) => Verdict::Answer(said),
            Err(why) => Verdict::Refuse(why),
        };
        actions.push(Action::Decide { session: lead.to_owned(), ask: id, verdict });
    }

    fn do_call(
        &mut self,
        lead: &str,
        id: &str,
        call: Call,
        actions: &mut Vec<Action>,
    ) -> Result<Option<String>, String> {
        let look = |look: Look| Action::Look { session: lead.to_owned(), ask: id.to_owned(), look: Box::new(look) };
        match call {
            Call::List => Ok(Some(self.listing(lead))),
            Call::Search(words) => {
                let agent = self.threads.get(lead).map(|thread| thread.session.agent.clone()).unwrap_or_default();
                actions.push(look(Look::Search { agent, lead: lead.to_owned(), words }));
                Ok(None)
            }
            Call::Read(session, before) => {
                let known = self.fellow(lead, &session)?;
                let (standing, hold) = (self.standing_words(known), Hold::of(known.led.as_ref(), lead));
                // What is in memory is newer than what was saved. A copy of it copies pointers.
                let held = self.threads.get(&session).filter(|thread| thread.loaded);
                let held = held.map(|thread| Box::new(thread.session.clone()));
                actions.push(look(Look::Page { id: session, held, standing, hold, before }));
                Ok(None)
            }
            Call::Models => {
                let agent = self.agent_of(lead).ok_or("the agent is gone")?;
                Ok(Some(self.models_told(&agent)))
            }
            Call::Start(brief) => self.start_asked(lead, brief, actions).map(Some),
            Call::Model(session, wish) => self.model_set(lead, &session, &wish, actions).map(Some),
            Call::Message(session, text) => self.message(lead, &session, &text, actions).map(Some),
            Call::Stop(session) => self.stop_led(lead, &session, actions).map(Some),
            Call::Access(session, why) => self.access_asked(lead, &session, why, actions).map(Some),
            Call::Release(session) => self.release(lead, &session, actions).map(Some),
            Call::Settle(session, request, settled) => {
                self.settle(lead, &session, &request, settled, actions).map(Some)
            }
        }
    }

    /// The session `session` of the same agent as the lead `lead`.
    fn fellow(&self, lead: &str, session: &str) -> Result<&SessionSummary, String> {
        if session == lead {
            return Err("that is this conversation".to_owned());
        }
        let own = self.threads.get(lead).ok_or("this conversation is gone")?;
        if let Some(known) = self.sessions.iter().find(|one| one.id == session && one.agent == own.session.agent) {
            return Ok(known);
        }
        if own.desk.cards.iter().any(|card| matches!(card, Card::Start(new) if new.id == session)) {
            return Err("the user has not said yes to that one yet: the app tells you what they say".to_owned());
        }
        Err(format!("this agent has no session {session}: `list_sessions` names them"))
    }

    /// The same, when the lead may steer it now.
    pub(super) fn mine(&self, lead: &str, session: &str) -> Result<&SessionSummary, String> {
        let known = self.fellow(lead, session)?;
        match Hold::of(known.led.as_ref(), lead) {
            Hold::User => return Err("that session is the user's: ask for it with `request_access`".to_owned()),
            Hold::Held => {
                return Err(
                    "the user took that session back: ask for it with `request_access` if you need it".to_owned()
                );
            }
            Hold::Lead => {}
        }
        let provider = self.agent_of(session).map_or_else(|| known.provider.clone(), |agent| agent.connection);
        if self.hands_on(&provider) {
            return Err(
                "its provider's terms want the user behind every message, so only they write there: tell them \
                 what you would have it do"
                    .to_owned(),
            );
        }
        Ok(known)
    }

    /// Every session of the agent but the lead itself, as `list_sessions` tells them.
    fn listing(&self, lead: &str) -> String {
        let agent = self.threads.get(lead).map(|thread| thread.session.agent.as_str()).unwrap_or_default();
        let others = self.sessions.iter().filter(|known| known.agent == agent && known.id != lead);
        let listed = |known| {
            let (provider, model) = self.runs_on(known);
            let provider = provider.map(|provider| provider.name).unwrap_or_default();
            let runs_on: Vec<&str> = [provider.as_str(), &model].into_iter().filter(|name| !name.is_empty()).collect();
            Listed {
                known,
                standing: self.standing_words(known),
                hold: Hold::of(known.led.as_ref(), lead),
                runs_on: runs_on.join(", "),
            }
        };
        let folders = self.agents.iter().find(|one| one.id == agent).map(|agent| self.folders_of(agent));
        lead::listing(others.map(listed).collect(), &folders.unwrap_or_default(), unix_now(), self.room(lead))
    }

    /// What the session `known` runs on: its provider, and its model and effort as the user knows them. The name
    /// is kept a moment, as rows show it on every frame and it is looked up in the provider's whole list.
    fn runs_on(&self, known: &SessionSummary) -> (Option<Connection>, String) {
        /// How long a model's name is taken as it was: the provider's list may come in meanwhile.
        const KEPT: Duration = Duration::from_secs(2);
        // One whose messages are still being read is what the list knows of it.
        let own = self.threads.get(&known.id).filter(|thread| thread.loaded).map(|thread| &thread.session);
        let of = |own: &Session| (own.provider.clone(), own.model.clone(), own.effort.clone());
        let kept = || (known.provider.clone(), known.model.clone(), known.effort.clone());
        let (provider, model, effort) = own.map_or_else(kept, of);
        let (provider, model, effort) = match self.config.connection(&provider) {
            Some(provider) => (Some(provider), model, effort),
            // One that never chose, or whose provider is gone, thinks with what its agent does.
            None => match self.agents.iter().find(|agent| agent.id == known.agent) {
                Some(agent) => (self.connection(agent), agent.model.clone(), agent.effort.clone()),
                None => (None, String::new(), String::new()),
            },
        };
        let Some(provider) = provider else { return (None, String::new()) };
        let key = (provider.id.clone(), model, effort);
        let mut names = self.model_names.borrow_mut();
        let name = match names.get(&key) {
            Some((at, name)) if at.elapsed() < KEPT => name.clone(),
            _ => {
                let choice = self.model_in_use(&provider, &key.1);
                // A list that is not in yet says so where the user picks; here nothing is said.
                let effort = Self::effort_in_use(provider.kind, &choice, &key.2);
                let name = match (key.1.is_empty() && choice.value.is_empty(), effort.is_empty()) {
                    (true, _) => String::new(),
                    (_, true) => choice.label,
                    _ => format!("{} · {}", choice.label, effort_label(&effort)),
                };
                names.insert(key, (Instant::now(), name.clone()));
                name
            }
        };
        (Some(provider), name)
    }

    /// How the session `known` stands, in words the lead reads.
    pub(super) fn standing_words(&self, known: &SessionSummary) -> String {
        let waits = known.led.as_ref().is_some_and(|led| !led.waiting.is_empty());
        let idle = match (waits, self.runs_unasked(known)) {
            (true, true) => "waits for room to start on what you said",
            (true, false) => "cannot start on what you said: the user has to see to its provider first",
            (false, _) => lead::IDLE,
        };
        let Some(thread) = self.threads.get(&known.id) else { return idle.to_owned() };
        if let Some(ask) = thread.asks.first() {
            let who = if self.passed(&known.id, &ask.id) { "waits for the user" } else { "waits for an answer" };
            return format!("{who}: it asks to use {} (request {})", ask.tool, ask.id);
        }
        if thread.busy {
            let minutes = thread.started.map_or(0, |at| at.elapsed().as_secs() / 60);
            let doing = thread.doing_now();
            let doing = if doing.is_empty() { String::new() } else { format!(", on: {doing}") };
            return format!("at work for {minutes} min{doing}");
        }
        if let Some(resume) = &thread.resume {
            return format!("out of usage, goes on by itself {}", until(unix_now(), resume.at));
        }
        if thread.at_work() {
            return "its turn is over, but something it started still runs in the background".to_owned();
        }
        match thread.trouble() {
            "" => idle.to_owned(),
            why => format!("its last turn failed: {}", one_line(why)),
        }
    }

    /// Whether the request `ask` of `session` was left to the user by its lead.
    fn passed(&self, session: &str, ask: &str) -> bool {
        self.threads.values().any(|thread| thread.desk.cards.iter().any(|card| is_passed(card, session, ask)))
    }

    /// The lead wants a new session: it is made at once where the user allowed that, and waits on a card
    /// otherwise.
    fn start_asked(&mut self, lead: &str, brief: Brief, actions: &mut Vec<Action>) -> Result<String, String> {
        let agent = self.agent_of(lead).ok_or("the agent is gone")?;
        if self.hands_on(&agent.connection) {
            return Err("this provider's terms want the user behind every message: they start sessions".to_owned());
        }
        let thread = self.threads.get(lead).ok_or("this conversation is gone")?;
        let (folder, known) = match lead::place(&brief.folder, &self.folders_of(&agent))? {
            Place::Nowhere => (String::new(), true),
            Place::Known(folder) => (folder, true),
            Place::New(folder) => (folder, false),
        };
        let thinks = self.wished(&agent, &brief.wish)?;
        let paid = self.is_paid_apart(&agent, &thinks.connection);
        let mut session = Session::new(&agent.id);
        let apart = brief.worktree != Some(false) && lead::in_repository(Path::new(&folder));
        session.worktree = apart.then(atroxabot_core::Worktree::default);
        session.workdir = folder;
        (session.title, session.named) = (brief.title, true);
        // It thinks with what the lead thinks with, which the user chose under this message box, but for what
        // the lead named.
        session.keep_choice(&thinks);
        let asked = lead::asked_line(&brief.words);
        session.led = Some(Led { by: lead.to_owned(), held: false, waiting: brief.words, asked });
        let (id, title) = (session.id.clone(), session.title.clone());
        // What it is and who else is there, so that the lead knows it for what it is from the first.
        let place = if session.workdir.is_empty() { "none" } else { &session.workdir };
        let facts =
            format!("\nid: {id}\nfolder: {place}\n{}{}", self.runs_on_told(&thinks), self.company(lead, &session));
        // Free to start sessions is that where the user works, on what they pay for anyway: another folder, and
        // a provider paid by use, they always see first, however much the agent may do by itself.
        let free = thread.session.lead.is_some_and(|lead| lead.free);
        if known && !paid && (free || agent.autonomy == Autonomy::Full) {
            self.create(session, actions);
            self.pump(lead, actions);
            let how =
                if self.is_put_to_work(&id) { "It is at work" } else { "It starts when another of yours is done" };
            return Ok(format!("{how}. The app tells you when it finishes, fails or asks.{facts}"));
        }
        let thread = self.threads.get_mut(lead).ok_or("this conversation is gone")?;
        let starts = thread.desk.cards.iter().filter(|card| matches!(card, Card::Start(_))).count();
        if starts >= ASKED_MOST {
            return Err(format!("{starts} sessions wait for the user's yes already: let them answer first"));
        }
        thread.desk.cards.push(Card::Start(Arc::new(session)));
        if starts == 0 {
            self.tell(lead, Kind::Approval, &format!("Start a session: {title}"), actions);
        }
        Ok(format!(
            "The user is asked for their go-ahead, here. If they say yes it starts by itself, and the app tells you when \
             it finishes, fails or asks; if they say no, you are told that. Start what else is needed, then end your \
             turn.{facts}"
        ))
    }

    /// Lists the new `session` and keeps it; what it is told waits with it.
    fn create(&mut self, session: Session, actions: &mut Vec<Action>) {
        self.sessions.insert(0, session.summary());
        actions.push(Action::SaveSession(Box::new(session.clone())));
        self.threads.insert(session.id.clone(), Thread::new(session));
    }

    /// Whether `session` is at work, or goes to work as soon as its messages are read.
    fn is_put_to_work(&self, session: &str) -> bool {
        self.threads.get(session).is_some_and(|thread| thread.busy || thread.desk.due)
    }

    /// Puts what waits for room to work, the longest waiting first, while there is room. One that cannot be
    /// sent to waits on, and stands in no other's way.
    pub(super) fn pump(&mut self, lead: &str, actions: &mut Vec<Action>) {
        // New sessions go on top of the list, so the oldest is the last.
        let ready = |known: &&SessionSummary| {
            in_line(known, lead) && !self.is_put_to_work(&known.id) && self.runs_unasked(known)
        };
        let line: Vec<String> = self.sessions.iter().rev().filter(ready).map(|known| known.id.clone()).collect();
        for next in line {
            if self.room(lead) == 0 {
                return;
            }
            self.start_waiting(lead, &next, actions);
        }
    }

    /// Has `session` start on what waits for it, once its messages are in.
    fn start_waiting(&mut self, lead: &str, session: &str, actions: &mut Vec<Action>) {
        self.remember(session, actions);
        let Some(thread) = self.threads.get_mut(session) else { return };
        if thread.loaded {
            self.send_waiting(lead, session, actions);
        } else {
            thread.desk.due = true;
        }
    }

    /// Sends `session` what waits for it. What cannot go (a notice says why) waits on.
    fn send_waiting(&mut self, lead: &str, session: &str, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session).filter(|thread| thread.loaded && !thread.busy) else {
            return;
        };
        let Some(led) = thread.session.led.as_mut().filter(|led| led.by == lead) else { return };
        let words = std::mem::take(&mut led.waiting);
        if words.is_empty() {
            return;
        }
        let out = Outgoing { text: &words, by: Sender::Lead, note: lead::FROM_LEAD, ..Outgoing::default() };
        let went = self.dispatch(session, &out, actions);
        if !went && let Some(led) = self.threads.get_mut(session).and_then(|thread| thread.session.led.as_mut()) {
            led.waiting = words;
        }
        self.touch_summary(session);
    }

    /// The lead writes to a session it steers.
    fn message(&mut self, lead: &str, session: &str, text: &str, actions: &mut Vec<Action>) -> Result<String, String> {
        self.mine(lead, session)?;
        let called = self.called(session);
        // One at work reads it at its next step; one a usage limit holds, when it goes on.
        if let Some(thread) = self.threads.get_mut(session)
            && (thread.busy || thread.resume.is_some())
        {
            let when = if thread.busy { "at its next step" } else { "when its usage limit lifts" };
            let id = atroxabot_core::new_id();
            let message = FollowUp { id, text: text.to_owned(), files: Vec::new(), by: Sender::Lead };
            thread.follow_ups.push(Waiting { message, sent: false });
            self.mark(session, actions, |led| {
                if let Some(led) = led {
                    led.asked = lead::asked_line(text);
                }
            });
            self.hand_over(session, actions);
            return Ok(format!("{called} reads this {when}. The app tells you when it is done."));
        }
        if let Some(why) = self.agent_of(session).and_then(|agent| self.held_up(&agent)) {
            return Err(format!("it cannot answer now, which only the user can mend. They would read: {why}"));
        }
        self.mark(session, actions, |led| {
            if let Some(led) = led {
                add_waiting(led, text);
                led.asked = lead::asked_line(text);
            }
        });
        self.pump(lead, actions);
        Ok(if self.is_put_to_work(session) {
            format!("{called} is at work on this. The app tells you when it is done.")
        } else {
            format!(
                "{called} starts on this as soon as there is room for it to work. The app tells you when it is done."
            )
        })
    }

    /// The lead stops a session it steers.
    fn stop_led(&mut self, lead: &str, session: &str, actions: &mut Vec<Action>) -> Result<String, String> {
        self.mine(lead, session)?;
        self.mark(session, actions, |led| {
            if let Some(led) = led {
                led.waiting.clear();
            }
        });
        let thread = self.threads.get_mut(session).ok_or("that session is gone")?;
        thread.follow_ups.retain(|waiting| waiting.message.by.is_user());
        (thread.desk.due, thread.resume) = (false, None);
        if !thread.busy {
            return Ok(format!("Nothing runs in {} now, and nothing waits for it.", self.called(session)));
        }
        (thread.stopping, thread.desk.stopped_by_lead) = (true, true);
        thread.stop_asked.get_or_insert_with(std::time::Instant::now);
        "Stopping…".clone_into(&mut thread.status);
        actions.push(Action::Stop(session.to_owned()));
        Ok(format!("{} stops. What it did so far stays, and you can write to it again.", self.called(session)))
    }

    /// The lead asks for a session of the user's.
    fn access_asked(
        &mut self,
        lead: &str,
        session: &str,
        why: String,
        actions: &mut Vec<Action>,
    ) -> Result<String, String> {
        let known = self.fellow(lead, session)?;
        if Hold::of(known.led.as_ref(), lead) == Hold::Lead {
            return Ok("You steer that session already.".to_owned());
        }
        if self.hands_on(&known.provider) {
            return Err("its provider's terms want the user behind every message: it can only be read".to_owned());
        }
        let title = known.title.clone();
        let asked = "The user is asked, here. The app tells you what they say: carry on, or end your turn.".to_owned();
        let thread = self.threads.get_mut(lead).ok_or("this conversation is gone")?;
        let same = |card: &Card| matches!(card, Card::Access { session: other, .. } if other == session);
        if thread.desk.cards.iter().any(same) {
            return Ok(asked);
        }
        thread.desk.cards.push(Card::Access { session: session.to_owned(), why });
        self.tell(lead, Kind::Approval, &format!("Let the lead work in: {title}"), actions);
        Ok(asked)
    }

    /// The lead gives a session back: it is an ordinary one of the user's again.
    fn release(&mut self, lead: &str, session: &str, actions: &mut Vec<Action>) -> Result<String, String> {
        let known = self.fellow(lead, session)?;
        if Hold::of(known.led.as_ref(), lead) == Hold::User {
            return Ok("That session is the user's already.".to_owned());
        }
        let works = |thread: &Thread| thread.busy || thread.desk.due || !thread.asks.is_empty();
        if self.threads.get(session).is_some_and(works) && self.steered(session).is_some() {
            return Err("it is at work for you: give it back once it is done, or stop it first".to_owned());
        }
        self.mark(session, actions, |led| *led = None);
        self.pump(lead, actions);
        Ok(format!("{} is the user's again. You can still read it.", self.called(session)))
    }

    /// The lead answers what a session it steers asks, or leaves it to the user.
    fn settle(
        &mut self,
        lead: &str,
        session: &str,
        request: &str,
        settled: Settled,
        actions: &mut Vec<Action>,
    ) -> Result<String, String> {
        self.mine(lead, session)?;
        let asks = self.threads.get(session).map(|thread| thread.asks.as_slice()).unwrap_or_default();
        let Some(ask) = asks.iter().find(|ask| ask.id == request).cloned() else {
            return Err("that request is not open any more: it was answered, or its turn ended".to_owned());
        };
        // What was left to the user stays theirs, until they wrote here: that may be their answer.
        let own = self.threads.get(lead).ok_or("this conversation is gone")?;
        let wrote = heard(&own.session);
        let with_them = own.desk.cards.iter().any(|card| {
            is_passed(card, session, request) && matches!(card, Card::Passed { heard, .. } if *heard == wrote)
        });
        if with_them {
            return Err("that request is with the user: they answer it on its card, or tell you here".to_owned());
        }
        let is_question = ask.tool == question::TOOL;
        let verdict = match settled {
            Settled::User(said) => {
                self.pass(lead, session, &ask, said, actions);
                return Ok("The user sees it here and answers it.".to_owned());
            }
            _ if lead::only_the_users(&ask) => {
                return Err("only the user may answer that one: leave it to them with `user`".to_owned());
            }
            Settled::Allow if is_question => {
                return Err("it asks a question: `answer` it, or leave it to the `user`".to_owned());
            }
            Settled::Allow => Verdict::Allow,
            Settled::Answer(answers) => Verdict::Answer(lead::answered(&ask, &answers)?),
            Settled::Deny(why) if why.is_empty() => Verdict::Refuse("Your lead said no to this.".to_owned()),
            Settled::Deny(why) => Verdict::Refuse(format!("Your lead said no to this: {why}")),
        };
        self.answer(session, request, verdict, actions);
        self.drop_closed(lead);
        Ok(format!("Answered: {} goes on.", self.called(session)))
    }

    /// The turn of the lead `lead` is over: what it was told a session asks, and neither settled nor left
    /// to the user, is the user's now; so is what it was not told yet, when it cannot go on by itself. A
    /// session never waits for an answer nobody is working on.
    pub(super) fn leave_unsettled(&mut self, lead: &str, actions: &mut Vec<Action>) {
        let Some(own) = self.threads.get(lead) else { return };
        let can = self.lead_can(lead);
        let mut left = Vec::new();
        for thread in self.steered_by(lead) {
            let session = thread.session.id.as_str();
            let untold = |ask: &str| can && own.desk.news.iter().any(|news| tells_of(news, session, ask));
            let asks = thread.asks.iter().filter(|ask| !untold(&ask.id) && !self.passed(session, &ask.id));
            left.extend(asks.map(|ask| (session.to_owned(), ask.clone())));
        }
        for (session, ask) in left {
            self.pass(lead, &session, &ask, String::new(), actions);
        }
    }

    /// Puts the request `ask` of `session` on a card in the lead's conversation, with what the lead `said`.
    fn pass(&mut self, lead: &str, session: &str, ask: &Ask, said: String, actions: &mut Vec<Action>) {
        self.remember(lead, actions);
        let Some(thread) = self.threads.get_mut(lead) else { return };
        let heard = heard(&thread.session);
        thread.desk.news.retain(|news| !tells_of(news, session, &ask.id));
        // Left to them once more, it is one card still.
        thread.desk.cards.retain(|card| !is_passed(card, session, &ask.id));
        thread.desk.cards.push(Card::Passed { session: session.to_owned(), ask: ask.id.clone(), said, heard });
        let (kind, about) = super::asked_for(ask);
        self.tell(lead, kind, &about, actions);
    }

    // What the lead is told.

    /// Something happened to `session`, which the lead `lead` has: it is told as soon as it is free, or
    /// with the next thing it is told where it need not see to it.
    fn report(&mut self, lead: &str, session: &str, what: What, actions: &mut Vec<Action>) {
        let known = self.sessions.iter().find(|known| known.id == session);
        let mut news = News::of(session, known.map(|known| known.title.as_str()).unwrap_or_default(), what);
        // A worktree is where its changes are looked at; the project is what tells it from the others.
        news.folder = known.map(|known| known.folder.clone()).unwrap_or_default();
        if let Some(tree) = known.and_then(|known| known.worktree.as_ref()) {
            news.folder =
                format!("{} (worktree {}, branch {}, from {})", news.folder, tree.path, tree.branch, tree.base);
        }
        if matches!(news.what, What::Finished(_) | What::Failed(_)) {
            news.changed = self.changes_told(session);
        }
        self.report_as(lead, news, actions);
        self.wake(lead, actions);
    }

    /// Puts `news` on the desk of the lead `lead`.
    fn report_as(&mut self, lead: &str, news: News, actions: &mut Vec<Action>) {
        self.remember(lead, actions);
        let Some(thread) = self.threads.get_mut(lead) else { return };
        // Only the last of what happened to a session is news, and what it asked before that is over; what
        // it asks, it may ask twice at once.
        let both = |old: &News| matches!((&old.what, &news.what), (What::Asks(_), What::Asks(_)));
        thread.desk.news.retain(|old| old.id != news.id || both(old));
        thread.desk.news.push(news);
    }

    /// How much news needs the lead `lead` while only the user can have it go on.
    pub(super) fn news_waits(&self, lead: &str) -> usize {
        // One a usage limit holds says when it goes on by itself.
        let held =
            |thread: &&Thread| !thread.desk.news.is_empty() && thread.loaded && !thread.busy && thread.resume.is_none();
        let Some(thread) = self.threads.get(lead).filter(held).filter(|_| !self.lead_can(lead)) else { return 0 };
        thread.desk.news.iter().filter(|news| wakes(&news.what)).count()
    }

    /// The user lets the lead go on with the news that waits.
    pub(super) fn go_on_with_news(&mut self, lead: &str, actions: &mut Vec<Action>) {
        if let Some(thread) = self.threads.get_mut(lead) {
            (thread.desk.halted, thread.desk.wakes) = (false, 0);
            // What they sent and it did not read goes first, and takes the news along.
            if !thread.busy && !thread.follow_ups.is_empty() {
                self.send_follow_ups(lead, false, actions);
                return;
            }
        }
        // Where something still keeps it from answering, a notice says what.
        self.tell_news(lead, actions);
    }

    /// Tells the lead `lead` its news, when there is some it has to see to and it is free to. What its
    /// sessions ask while it cannot is the user's.
    pub(super) fn wake(&mut self, lead: &str, actions: &mut Vec<Action>) {
        if self.lead_can(lead) {
            self.tell_news(lead, actions);
        } else if self.threads.get(lead).is_some_and(|thread| thread.loaded && !thread.busy) {
            self.leave_unsettled(lead, actions);
        }
    }

    fn tell_news(&mut self, lead: &str, actions: &mut Vec<Action>) {
        let free = |thread: &Thread| {
            thread.session.lead.is_some()
                && thread.loaded
                && !thread.busy
                && thread.queued.is_empty()
                && thread.follow_ups.is_empty()
                && !thread.desk.news.is_empty()
        };
        if !self.threads.get(lead).is_some_and(free) {
            return;
        }
        self.drop_stale_news(lead);
        let Some(thread) = self.threads.get_mut(lead) else { return };
        if !thread.desk.news.iter().any(|news| wakes(&news.what)) {
            return;
        }
        let news = std::mem::take(&mut thread.desk.news);
        thread.desk.wakes += 1;
        let (shown, note) = lead::wake(&news);
        let out = Outgoing { text: &shown, by: Sender::App, note: &note, ..Outgoing::default() };
        if !self.dispatch(lead, &out, actions)
            && let Some(thread) = self.threads.get_mut(lead)
        {
            thread.desk.news = news;
        }
    }

    /// A request that was answered since is no news.
    fn drop_stale_news(&mut self, lead: &str) {
        let Some(thread) = self.threads.get_mut(lead) else { return };
        let mut news = std::mem::take(&mut thread.desk.news);
        news.retain(|news| match &news.what {
            What::Asks(ask) => self.is_open(&news.id, &ask.id),
            _ => true,
        });
        if let Some(thread) = self.threads.get_mut(lead) {
            thread.desk.news = news;
        }
    }

    /// Whether the request `ask` of `session` still waits for an answer.
    fn is_open(&self, session: &str, ask: &str) -> bool {
        self.threads.get(session).is_some_and(|thread| thread.asks.iter().any(|open| open.id == ask))
    }

    /// What goes before a message the user writes to the lead `lead`: the news it was not told, and that
    /// the app was started again, which ended whatever its sessions were doing.
    pub(super) fn lead_note(&mut self, lead: &str) -> String {
        self.drop_stale_news(lead);
        let first = self.leads_met.insert(lead.to_owned());
        let had = self.sessions.iter().any(|known| known.led.as_ref().is_some_and(|led| led.by == lead));
        let Some(thread) = self.threads.get_mut(lead) else { return String::new() };
        let news = lead::aside(&std::mem::take(&mut thread.desk.news));
        let again = if first && had && !thread.session.entries.is_empty() {
            "(The app was started again since your last turn: what your sessions were doing then has ended, and what you \
             had asked the user for is no longer open. `list_sessions` says how each stands.)"
        } else {
            ""
        };
        [again, news.as_str()].into_iter().filter(|note| !note.is_empty()).collect::<Vec<_>>().join("\n\n")
    }

    /// `session` asks for `ask`. Returns whether that went to its lead's conversation, so that nothing is
    /// told of it here.
    pub(super) fn lead_hears_ask(&mut self, session: &str, ask: &Ask, actions: &mut Vec<Action>) -> bool {
        let Some(lead) = self.steered(session) else { return false };
        if lead::only_the_users(ask) || !self.lead_can(&lead) {
            self.pass(&lead, session, ask, String::new(), actions);
        } else {
            self.report(&lead, session, What::Asks(Box::new(ask.clone())), actions);
        }
        true
    }

    /// The turn of `session` ended as `what` says and nothing went on by itself: its lead is told, and
    /// what waited for room gets it. Returns whether the lead sees to it.
    pub(super) fn lead_hears_end(&mut self, session: &str, what: What, actions: &mut Vec<Action>) -> bool {
        let Some(lead) = self.steered(session) else { return false };
        // That it stopped a session itself is no news to it.
        let own_stop = |thread: &mut Thread| std::mem::take(&mut thread.desk.stopped_by_lead);
        let quiet = self.threads.get_mut(session).is_some_and(own_stop) && !matches!(what, What::Failed(_));
        if !quiet {
            self.report(&lead, session, what, actions);
        }
        self.pump(&lead, actions);
        self.lead_can(&lead)
    }

    /// How the turn of `session` that just ended went, for its lead.
    pub(super) fn ended_as(&self, session: &str, stopped: bool, failed: Option<String>) -> What {
        if stopped {
            return What::Stopped;
        }
        let words = || self.threads.get(session).map(|thread| last_words(&thread.session).to_owned());
        failed.map_or_else(|| What::Finished(words().unwrap_or_default()), What::Failed)
    }

    // What the user does.

    /// The user writes in `session`: one their lead steers is theirs from now on, and a lead they had
    /// stopped goes on.
    pub(super) fn user_writes(&mut self, session: &str, actions: &mut Vec<Action>) {
        if let Some(thread) = self.threads.get_mut(session) {
            (thread.desk.halted, thread.desk.wakes) = (false, 0);
        }
        self.take_back(session, actions);
    }

    /// The user takes `session` over from their lead, until they give it back.
    pub(super) fn take_back(&mut self, session: &str, actions: &mut Vec<Action>) {
        let Some(lead) = self.steered(session) else { return };
        self.mark(session, actions, |led| {
            if let Some(led) = led {
                led.held = true;
            }
        });
        // What the lead wrote and it did not read yet waits with it, for when it is given back.
        if let Some(thread) = self.threads.get_mut(session) {
            let theirs = |waiting: &Waiting| waiting.message.by == Sender::Lead && !waiting.sent;
            let unread: Vec<Waiting> = thread.follow_ups.extract_if(.., |waiting| theirs(waiting)).collect();
            if !unread.is_empty() {
                self.mark(session, actions, |led| {
                    if let Some(led) = led {
                        for waiting in &unread {
                            add_waiting(led, &waiting.message.text);
                        }
                    }
                });
            }
        }
        // What it asked is the user's to answer, where they are.
        self.forget_cards(&lead, session);
        self.report(&lead, session, What::TakenOver, actions);
        self.pump(&lead, actions);
    }

    /// The user gives `session` to the lead of its agent, or gives it back.
    pub(super) fn give_to_lead(&mut self, session: &str, actions: &mut Vec<Action>) {
        let Some(known) = self.sessions.iter().find(|known| known.id == session && !known.lead) else { return };
        let Some(lead) = self.lead_of(&known.agent).map(|lead| lead.id.clone()) else { return };
        if self.hands_on(&known.provider) {
            self.notify("On this provider only you write: your lead can read the session, but not steer it.".into());
            return;
        }
        let by = lead.clone();
        self.mark(session, actions, |led| match led.as_mut().filter(|led| led.by == by) {
            Some(led) => led.held = false,
            None => *led = Some(Led { by, ..Led::default() }),
        });
        // What it asks meanwhile is the lead's to see to from now on.
        let asks = self.threads.get(session).map(|thread| thread.asks.clone()).unwrap_or_default();
        if asks.is_empty() {
            self.report(&lead, session, What::Given, actions);
        }
        for ask in asks {
            self.lead_hears_ask(session, &ask, actions);
        }
        self.pump(&lead, actions);
    }

    /// What of `session` waits on a card in the conversation of the lead `lead` is over.
    fn forget_cards(&mut self, lead: &str, session: &str) {
        if let Some(thread) = self.threads.get_mut(lead) {
            thread.desk.cards.retain(|card| match card {
                Card::Passed { session: of, .. } | Card::Access { session: of, .. } => of != session,
                Card::Start(_) => true,
            });
        }
    }

    /// `session` is about to be deleted, or to go to another agent (`what`): its lead is told with the next
    /// thing it is told, and the room it took is free once it is gone.
    pub(super) fn lead_loses(&mut self, session: &str, what: What, actions: &mut Vec<Action>) -> Option<String> {
        let has = self.led(session).map(|(lead, _)| lead.to_owned());
        // One it only asked for is news to it too.
        let lead = has.or_else(|| {
            let agent = &self.sessions.iter().find(|known| known.id == session)?.agent;
            let asked = |card: &Card| matches!(card, Card::Access { session: of, .. } if of == session);
            let lead = self.lead_of(agent).map(|lead| lead.id.clone())?;
            self.threads.get(&lead)?.desk.cards.iter().any(asked).then_some(lead)
        })?;
        self.forget_cards(&lead, session);
        if self.threads.contains_key(&lead) {
            self.report(&lead, session, what, actions);
        }
        Some(lead)
    }

    /// Whether the user's answer to `card` is still waited for: a request may have been answered elsewhere.
    fn still_waits(&self, card: &Card) -> bool {
        match card {
            Card::Passed { session, ask, .. } => self.is_open(session, ask),
            Card::Access { session, .. } => self.sessions.iter().any(|known| known.id == *session),
            Card::Start(_) => true,
        }
    }

    /// Takes the cards off the open page that nothing waits behind any more.
    pub(super) fn tidy_cards(&mut self) {
        if let Some(lead) = self.current.clone() {
            self.drop_closed(&lead);
        }
    }

    /// The same for the lead `lead`.
    fn drop_closed(&mut self, lead: &str) {
        let Some(thread) = self.threads.get_mut(lead).filter(|thread| !thread.desk.cards.is_empty()) else { return };
        let mut cards = std::mem::take(&mut thread.desk.cards);
        cards.retain(|card| self.still_waits(card));
        if let Some(thread) = self.threads.get_mut(lead) {
            thread.desk.cards = cards;
        }
    }

    /// The oldest request the open page shows, and the session it is of: its session's own first, then
    /// what the lead left to the user.
    fn facing_request(&self) -> Option<(&str, &Ask, Option<&str>)> {
        let thread = self.thread()?;
        if let Some(ask) = thread.asks.first() {
            return Some((&thread.session.id, ask, None));
        }
        thread.desk.cards.iter().find_map(|card| match card {
            Card::Passed { session, ask, said, .. } => {
                let open = self.threads.get(session)?.asks.iter().find(|open| open.id == *ask)?;
                Some((session.as_str(), open, Some(said.as_str())))
            }
            _ => None,
        })
    }

    /// That request, with the session it is of.
    pub(super) fn facing_ask(&self) -> Option<(String, Ask)> {
        self.facing_request().map(|(session, ask, _)| (session.to_owned(), ask.clone()))
    }

    /// What the open page asks of the user: a request first, then what the lead wants.
    pub(super) fn facing(&self) -> Option<Facing> {
        let title = |id: &str| {
            self.sessions.iter().find(|known| known.id == id).map(|known| known.title.clone()).unwrap_or_default()
        };
        if let Some((session, ask, said)) = self.facing_request() {
            let passed = said.map(|said| (title(session), said.to_owned()));
            return Some(Facing::Ask { session: session.to_owned(), ask: Box::new(ask.clone()), passed });
        }
        let cards = &self.thread()?.desk.cards;
        let access = cards.iter().filter(|card| self.still_waits(card)).filter_map(|card| match card {
            Card::Access { session, why } => Some((session.clone(), why.clone())),
            _ => None,
        });
        let access: Vec<(String, String)> = access.collect();
        (!access.is_empty()).then_some(Facing::Access(access)).or_else(|| {
            let new = cards.iter().filter_map(|card| match card {
                Card::Start(session) => Some(Arc::clone(session)),
                _ => None,
            });
            let new: Vec<Arc<Session>> = new.collect();
            (!new.is_empty()).then_some(Facing::Start(new))
        })
    }

    /// Whether the open page asks for a yes or no to something the lead wants, and to no request.
    pub(super) fn facing_lead(&self) -> bool {
        // A request that was answered elsewhere asks for nothing, though its card is still there.
        let asks = |card: &Card| !matches!(card, Card::Passed { .. }) && self.still_waits(card);
        self.thread().is_some_and(|thread| thread.desk.cards.iter().any(asks)) && self.facing_request().is_none()
    }

    /// The user's answer to what the open page shows of the lead's: to let it have a session, or to start
    /// the ones it wants to (`always`: without asking from now on in this conversation). With a no goes
    /// what they wrote as the reason.
    pub(super) fn answer_lead(&mut self, yes: bool, always: bool, actions: &mut Vec<Action>) {
        let Some(lead) = self.current.clone() else { return };
        let Some(facing @ (Facing::Access(_) | Facing::Start(_))) = self.facing() else { return };
        let why = if yes { String::new() } else { self.composer.editor.take().trim().to_owned() };
        match facing {
            Facing::Access(asked) => {
                for (session, _) in &asked {
                    self.forget_cards(&lead, session);
                }
                for (session, _) in asked {
                    if yes {
                        self.give_to_lead(&session, actions);
                    } else {
                        self.report(&lead, &session, What::Refused(why.clone()), actions);
                    }
                }
            }
            Facing::Start(new) => {
                let Some(thread) = self.threads.get_mut(&lead) else { return };
                thread.desk.cards.retain(|card| !matches!(card, Card::Start(_)));
                if !yes {
                    for session in new {
                        let news = News::of(&session.id, &session.title, What::Refused(why.clone()));
                        self.report_as(&lead, news, actions);
                    }
                    self.wake(&lead, actions);
                    return;
                }
                if always {
                    thread.session.lead = Some(Lead { free: true });
                    actions.push(Action::SaveSession(Box::new(thread.session.clone())));
                }
                for session in new {
                    self.create(Arc::unwrap_or_clone(session), actions);
                }
                self.pump(&lead, actions);
            }
            Facing::Ask { .. } => {}
        }
    }

    /// Has `session` start on what waits for it, whatever else is at work: the user says so.
    pub(super) fn start_now(&mut self, session: &str, actions: &mut Vec<Action>) {
        if let Some(lead) = self.steered(session) {
            if self.agent_of(session).is_some_and(|agent| self.hands_on(&agent.connection)) {
                self.notify(
                    "On this provider only you write: your lead can read the session, but not steer it.".into(),
                );
                return;
            }
            self.start_waiting(&lead, session, actions);
        }
    }

    // What the page shows.

    /// The session `id` as the lead's page shows it, where the requests `left` ([`Desk::left_to_user`]) are
    /// the user's; `None` when there is none.
    pub(super) fn worker(&self, id: &str, left: &[(String, String)]) -> Option<Worker> {
        let known = self.sessions.iter().find(|known| known.id == id).or_else(|| {
            // The lead may have named it by its title.
            let named = self.titled(self.agent.as_deref()?, id);
            if let [one] = named.as_slice() { Some(*one) } else { None }
        });
        known.map(|known| self.as_worker(known, left))
    }

    /// The sessions the lead `lead` has, the ones that need the user first, then the ones at work.
    pub(super) fn workers(&self, lead: &str) -> Vec<Worker> {
        // One the user took back is theirs, like any other.
        let led = |known: &&SessionSummary| known.led.as_ref().is_some_and(|led| led.by == lead && !led.held);
        let left = self.threads.get(lead).map(|thread| thread.desk.left_to_user()).unwrap_or_default();
        let mut workers: Vec<(u64, Worker)> =
            self.sessions.iter().filter(led).map(|known| (known.updated, self.as_worker(known, &left))).collect();
        workers.sort_by_key(|(updated, worker)| {
            let rank = match worker.stand {
                Stand::AsksUser => 0,
                Stand::Asks | Stand::Working => 1,
                Stand::Waits => 2,
                Stand::Failed | Stand::Quiet => 3,
            };
            // Those at work stay where they are while they write.
            (rank, std::cmp::Reverse(if rank == 3 { *updated } else { 0 }))
        });
        workers.into_iter().map(|(_, worker)| worker).collect()
    }

    fn as_worker(&self, known: &SessionSummary, left: &[(String, String)]) -> Worker {
        let steered = known.led.as_ref().is_some_and(|led| !led.held);
        let (stand, words) = match self.threads.get(&known.id) {
            Some(thread) if !thread.asks.is_empty() => {
                let ask = &thread.asks[0];
                let is_question = ask.tool == question::TOOL;
                let is_left = left.iter().any(|(of, left)| *of == known.id && *left == ask.id);
                let about = one_line(if ask.summary.trim().is_empty() { &ask.tool } else { &ask.summary });
                match (!steered || is_left, is_question) {
                    (true, true) => (Stand::AsksUser, "Has a question for you".to_owned()),
                    (true, false) => (Stand::AsksUser, format!("Needs your yes: {about}")),
                    (false, true) => (Stand::Asks, "Has a question for the lead".to_owned()),
                    (false, false) => (Stand::Asks, format!("Asks the lead: {about}")),
                }
            }
            Some(thread) if thread.busy => {
                let mut doing = thread.doing_now();
                if doing.is_empty() {
                    "Working".clone_into(&mut doing);
                }
                let minutes = thread.started.map_or(0, |at| at.elapsed().as_secs() / 60);
                (Stand::Working, if minutes > 0 { format!("{doing} · {minutes} min") } else { doing })
            }
            Some(Thread { resume: Some(resume), .. }) => {
                (Stand::Waits, format!("Out of usage, goes on {}", until(unix_now(), resume.at)))
            }
            _ if known.led.as_ref().is_some_and(|led| !led.waiting.is_empty()) => {
                (Stand::Waits, "Waits for its turn".to_owned())
            }
            Some(thread) if thread.at_work() => (Stand::Working, "Runs something in the background".to_owned()),
            Some(thread) if !thread.trouble().is_empty() => (Stand::Failed, one_line(thread.trouble())),
            // What it said last, unless that is only what it was asked.
            _ if known.preview.is_empty() || known.preview == known.title => (
                Stand::Quiet,
                match ago(unix_now(), known.updated).as_str() {
                    "now" => "Changed just now".to_owned(),
                    when => format!("Changed {when} ago"),
                },
            ),
            _ => (Stand::Quiet, plain(&known.preview)),
        };
        let (provider, model) = self.runs_on(known);
        Worker {
            id: known.id.clone(),
            title: known.title.clone(),
            stand,
            words,
            provider,
            model,
            place: folder_label(&known.folder).to_owned(),
            apart: known.worktree.is_some(),
        }
    }

    /// The session `new` the lead wants to start, as its page shows it: with what it is told.
    pub(super) fn to_start(&self, new: &Session) -> Worker {
        let (provider, model) = self.runs_on(&new.summary());
        let brief = new.led.as_ref().map(|led| led.waiting.as_str()).unwrap_or_default();
        let line = brief.lines().map(|line| line.trim().trim_start_matches(['#', ' '])).find(|line| !line.is_empty());
        Worker {
            id: new.id.clone(),
            title: new.title.clone(),
            stand: Stand::Quiet,
            words: one_line(line.unwrap_or_default()),
            provider,
            model,
            place: folder_label(&new.workdir).to_owned(),
            apart: new.worktree.is_some(),
        }
    }

    /// How many sessions of the lead `lead` are at work, and how many things on its page wait for the user.
    pub(super) fn lead_counts(&self, lead: &str) -> (usize, usize) {
        let working = self.steered_by(lead).filter(|thread| thread.busy).count();
        let Some(thread) = self.threads.get(lead) else { return (working, 0) };
        // The sessions it wants to start are one thing to say yes to, and so are those it asks for.
        let (mut starts, mut access, mut left) = (0, 0, 0);
        for card in thread.desk.cards.iter().filter(|card| self.still_waits(card)) {
            match card {
                Card::Start(_) => starts = 1,
                Card::Access { .. } => access = 1,
                Card::Passed { .. } => left += 1,
            }
        }
        // News that only the user can let it go on with is one more.
        let held = usize::from(self.news_waits(lead) > 0);
        (working, thread.asks.len() + starts + access + left + held)
    }
}

/// The words of `text`, the start of a reply, without its Markdown.
fn plain(text: &str) -> String {
    let words = crate::markdown::parse_inline(text.trim_start_matches(['#', '>', '-', '*', ' '])).text;
    // What is cut off closes no emphasis.
    words.replace("**", "").replace('`', "")
}

/// `text` as one line of at most a few words.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use atroxabot_core::{Agent, AgentEvent, Config, Connection};
    use serde_json::{Value, json};

    use super::super::tests::signed_in;
    use super::*;

    /// A shell whose agent has two sessions of the user's (`one`, `two`), and another agent's (`far`); its
    /// lead was written to and is at work. With it, the lead's id.
    pub(in crate::shell) fn begun() -> (Shell, String) {
        let (scout, other) = (Agent::new("Scout"), Agent::new("Other"));
        let saved = |id: &str, agent: &Agent, updated| SessionSummary {
            id: id.into(),
            agent: agent.id.clone(),
            title: format!("Session {id}"),
            provider: Connection::CLAUDE_AGENT.into(),
            updated,
            // The one folder the user works in: where a session starts that names none.
            folder: std::env::temp_dir().display().to_string(),
            ..SessionSummary::default()
        };
        let sessions = vec![saved("one", &scout, 30), saved("two", &scout, 20), saved("far", &other, 10)];
        let mut shell = Shell::new(Config::default(), vec![scout, other], sessions);
        signed_in(&mut shell);
        shell.open_lead(&mut Vec::new());
        assert!(shell.on_lead(), "the page of a lead yet to begin is the lead's");
        shell.send("Fix the parser and the docs", false, Vec::new(), &mut Vec::new());
        let lead = shell.current.clone().expect("the lead");
        assert!(shell.on_lead() && shell.threads[&lead].session.lead.is_some());
        (shell, lead)
    }

    /// The lead calls its tool `name`: what it is told, and what the app has to do.
    pub(in crate::shell) fn calls(
        shell: &mut Shell,
        lead: &str,
        name: &str,
        input: &Value,
    ) -> (Result<String, String>, Vec<Action>) {
        let mut actions = Vec::new();
        let event = AgentEvent::Host { id: "h1".into(), name: name.into(), input: input.to_string() };
        shell.agent_event(lead, event, &mut actions);
        let mut said = None;
        actions.retain(|action| match action {
            Action::Decide { session, ask, verdict } if session == lead && ask == "h1" => {
                said = Some(match verdict {
                    Verdict::Answer(said) => Ok(said.clone()),
                    Verdict::Refuse(why) => Err(why.clone()),
                    other => panic!("answered with {other:?}"),
                });
                false
            }
            _ => true,
        });
        (said.expect("every call is answered"), actions)
    }

    /// The id of the session the app told of as it was started.
    pub(in crate::shell) fn id_in(said: &str) -> String {
        said.lines().find_map(|line| line.strip_prefix("id: ")).expect("its id").to_owned()
    }

    /// The lead starts a session called `title`: its id.
    pub(in crate::shell) fn starts(shell: &mut Shell, lead: &str, title: &str) -> String {
        let (said, _) = calls(shell, lead, lead::START, &json!({ "title": title, "brief": format!("Do {title}.") }));
        id_in(&said.expect("started"))
    }

    /// A lead that may start sessions without asking, with a session of its own at work.
    pub(in crate::shell) fn at_work() -> (Shell, String, String) {
        let (mut shell, lead) = begun();
        if let Some(thread) = shell.threads.get_mut(&lead) {
            thread.session.lead = Some(Lead { free: true });
        }
        let worker = starts(&mut shell, &lead, "Parser");
        assert!(shell.threads[&worker].busy);
        (shell, lead, worker)
    }

    pub(in crate::shell) fn ends(shell: &mut Shell, session: &str) -> Vec<Action> {
        let mut actions = Vec::new();
        shell.agent_event(session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        actions
    }

    fn asks(shell: &mut Shell, session: &str, ask: Ask) -> Vec<Action> {
        let mut actions = Vec::new();
        shell.agent_event(session, AgentEvent::Permission(ask), &mut actions);
        actions
    }

    fn command(id: &str) -> Ask {
        Ask { id: id.into(), tool: "Bash".into(), summary: "cargo test".into(), ..Ask::default() }
    }

    /// The messages sent: to which session, whose, the words and the note before them.
    pub(in crate::shell) fn sent(actions: &[Action]) -> Vec<(String, Sender, String, String)> {
        let sent = |action: &Action| match action {
            Action::Send { session, .. } => match session.entries.last() {
                Some(Entry::User { text, note, by, .. }) => Some((session.id.clone(), *by, text.clone(), note.clone())),
                _ => None,
            },
            _ => None,
        };
        actions.iter().filter_map(sent).collect()
    }

    fn decided(actions: &[Action], of: &str) -> Vec<Verdict> {
        let of = |action: &Action| match action {
            Action::Decide { session, verdict, .. } if session == of => Some(verdict.clone()),
            _ => None,
        };
        actions.iter().filter_map(of).collect()
    }

    #[test]
    fn the_lead_sees_every_session_of_its_agent_and_no_other() {
        let (mut shell, lead) = begun();
        let (listed, _) = calls(&mut shell, &lead, "list_sessions", &json!({}));
        let listed = listed.expect("a listing");
        assert!(listed.starts_with("2 sessions"), "{listed}");
        assert!(listed.contains("id: one") && listed.contains("id: two") && !listed.contains("far"), "{listed}");
        assert!(!listed.contains(&lead), "it is not one of its own sessions");
        // One is read from the disk, off this thread: the answer comes later.
        let mut actions = Vec::new();
        let read = |session: &str| AgentEvent::Host {
            id: "h2".into(),
            name: "read_session".into(),
            input: json!({ "session": session }).to_string(),
        };
        shell.agent_event(&lead, read("one"), &mut actions);
        assert!(matches!(actions.as_slice(), [Action::Look { ask, .. }] if ask == "h2"));
        for other in ["far", "nowhere", lead.as_str()] {
            let (said, _) = calls(&mut shell, &lead, "read_session", &json!({ "session": other }));
            assert!(said.is_err(), "{other}");
        }
        // A session that is no lead has none of this, whatever its engine says.
        shell.open_session("one", &mut Vec::new());
        let (said, _) = calls(&mut shell, "one", "list_sessions", &json!({}));
        assert!(said.is_err());
    }

    #[test]
    fn a_session_it_starts_waits_for_a_yes_and_then_for_room() {
        let (mut shell, lead) = begun();
        let new: Vec<String> = (0..5).map(|n| starts(&mut shell, &lead, &format!("Piece {n}"))).collect();
        assert!(new.iter().all(|id| !shell.threads.contains_key(id)), "nothing starts before the yes");
        assert!(matches!(shell.facing(), Some(Facing::Start(new)) if new.len() == 5));
        assert_eq!(shell.lead_counts(&lead), (0, 1), "one thing to say yes to");
        let (said, _) = calls(&mut shell, &lead, "message_session", &json!({ "session": new[0], "text": "Hi" }));
        assert!(said.is_err_and(|why| why.contains("not said yes")));

        let mut actions = Vec::new();
        shell.answer_lead(true, false, &mut actions);
        let went = sent(&actions);
        assert_eq!(went.len(), 3, "as many at once as the settings say");
        // Said to come from the lead, to the session and in the conversation.
        assert!(went.iter().all(|(_, by, _, note)| *by == Sender::Lead && note.contains("From your lead")));
        assert_eq!(went.iter().map(|one| one.0.clone()).collect::<Vec<_>>(), new[..3], "in the order they were asked");
        assert_eq!(went[0].2, "Do Piece 0.");
        assert!(shell.facing().is_none() && shell.current.as_deref() == Some(lead.as_str()), "the page stays");

        // One is done: the next has its room, and the lead is told once its own turn is over.
        let next = ends(&mut shell, &new[1]);
        assert_eq!(sent(&next).iter().map(|one| one.0.clone()).collect::<Vec<_>>(), [new[3].clone()]);
        let woken = sent(&ends(&mut shell, &lead));
        assert!(matches!(woken.as_slice(), [(to, Sender::App, _, note)] if *to == lead && note.contains("finished")));
    }

    #[test]
    fn a_no_is_told_with_its_reason_and_always_asks_no_more() {
        let (mut shell, lead) = begun();
        starts(&mut shell, &lead, "Docs");
        ends(&mut shell, &lead);
        shell.composer.editor.insert("Do the parser first");
        let mut actions = Vec::new();
        shell.answer_lead(false, false, &mut actions);
        let told = sent(&actions);
        assert!(
            matches!(told.as_slice(), [(to, Sender::App, _, note)] if *to == lead && note.contains("parser first"))
        );
        assert!(shell.composer.editor.text().is_empty());

        starts(&mut shell, &lead, "Parser");
        shell.answer_lead(true, true, &mut Vec::new());
        let id = starts(&mut shell, &lead, "Docs");
        assert!(shell.threads[&id].busy && shell.facing().is_none());
    }

    #[test]
    fn a_session_of_the_users_is_steered_only_once_they_give_it() {
        let (mut shell, lead) = begun();
        let write = json!({ "session": "one", "text": "Also run the tests" });
        let (said, _) = calls(&mut shell, &lead, "message_session", &write);
        assert!(said.is_err_and(|why| why.contains("request_access")));
        let (said, _) = calls(&mut shell, &lead, lead::ACCESS, &json!({ "session": "one", "why": "To finish it" }));
        assert!(said.is_ok() && matches!(shell.facing(), Some(Facing::Access(asked)) if asked[0].0 == "one"));
        let mut actions = Vec::new();
        shell.answer_lead(true, false, &mut actions);
        assert_eq!(shell.steered("one").as_deref(), Some(lead.as_str()));
        // Several asked for are one card, and one answer.
        shell.sessions.push(SessionSummary { id: "three".into(), ..shell.sessions[0].clone() });
        for id in ["two", "three"] {
            calls(&mut shell, &lead, lead::ACCESS, &json!({ "session": id, "why": "The same" })).0.expect("asked");
        }
        assert!(matches!(shell.facing(), Some(Facing::Access(asked)) if asked.len() == 2));
        assert_eq!(shell.lead_counts(&lead).1, 1, "one thing to say yes to");
        shell.answer_lead(false, false, &mut Vec::new());
        assert!(shell.facing().is_none() && shell.steered("two").is_none() && shell.steered("three").is_none());
        // Its messages are read first: nothing is saved over them, and what it is told goes when they are in.
        assert!(!actions.iter().any(|action| matches!(action, Action::SaveSession(_))));
        let (said, actions) = calls(&mut shell, &lead, "message_session", &write);
        assert!(said.is_ok() && sent(&actions).is_empty());
        let saved = Session { id: "one".into(), ..Session::new(&shell.threads[&lead].session.agent) };
        let mut actions = Vec::new();
        shell.session_loaded("one", Ok(saved), &mut actions);
        assert!(
            matches!(sent(&actions).as_slice(), [(to, Sender::Lead, words, _)] if to == "one" && words == "Also run the tests")
        );
        assert!(shell.threads["one"].session.led.as_ref().is_some_and(|led| led.by == lead));

        // The user writes in it: it is theirs, and the lead keeps out until it is given back.
        ends(&mut shell, "one");
        shell.open_session("one", &mut Vec::new());
        shell.send("Wait, not like that", false, Vec::new(), &mut Vec::new());
        assert!(shell.steered("one").is_none());
        let (said, _) = calls(&mut shell, &lead, "message_session", &write);
        assert!(said.is_err_and(|why| why.contains("took that session back")));
        shell.give_to_lead("one", &mut Vec::new());
        let (said, _) = calls(&mut shell, &lead, "message_session", &write);
        assert!(said.is_ok_and(|said| said.contains("next step")), "it works: read at its next step");
        assert_eq!(shell.threads["one"].follow_ups[0].message.by, Sender::Lead);
    }

    #[test]
    fn the_lead_settles_what_its_sessions_ask() {
        let (mut shell, lead, worker) = at_work();
        let settle = |shell: &mut Shell, request: &str, more: Value| {
            let mut input = json!({ "session": worker, "request": request });
            for (key, value) in more.as_object().expect("an object") {
                input[key] = value.clone();
            }
            calls(shell, &lead, "settle_request", &input)
        };
        // While the lead is at work the news waits; free, it is woken with it, and the user hears nothing.
        let quiet = asks(&mut shell, &worker, command("a1"));
        assert!(sent(&quiet).is_empty() && !quiet.iter().any(|action| matches!(action, Action::Notify { .. })));
        let woken = sent(&ends(&mut shell, &lead));
        assert!(matches!(woken.as_slice(), [(_, Sender::App, _, note)] if note.contains("request: a1")));
        let (said, actions) = settle(&mut shell, "a1", json!({ "decision": "allow" }));
        assert!(said.is_ok() && matches!(decided(&actions, &worker).as_slice(), [Verdict::Allow]), "this once");
        assert!(shell.threads[&worker].asks.is_empty());
        let (said, _) = settle(&mut shell, "a1", json!({ "decision": "allow" }));
        assert!(said.is_err(), "it is answered once");

        asks(&mut shell, &worker, command("a2"));
        let (_, actions) = settle(&mut shell, "a2", json!({ "decision": "deny", "reason": "Not on main" }));
        assert!(matches!(decided(&actions, &worker).as_slice(), [Verdict::Refuse(why)] if why.contains("Not on main")));

        let input =
            json!({ "questions": [{ "question": "Which one?", "options": [{ "label": "A" }, { "label": "B" }] }] });
        let question = Ask { id: "q".into(), tool: question::TOOL.into(), input: input.to_string(), ..Ask::default() };
        asks(&mut shell, &worker, question);
        assert!(settle(&mut shell, "q", json!({ "decision": "allow" })).0.is_err(), "a question is answered");
        let (_, actions) = settle(&mut shell, "q", json!({ "decision": "answer", "answers": ["B"] }));
        assert!(
            matches!(decided(&actions, &worker).as_slice(), [Verdict::Answer(given)] if given.contains("\"Which one?\":\"B\""))
        );

        // What a server asks for never goes by the lead.
        let server = Ask { from: "Billing".into(), ..command("s") };
        asks(&mut shell, &worker, server);
        assert!(matches!(shell.facing(), Some(Facing::Ask { ask, .. }) if ask.id == "s"));
        assert!(settle(&mut shell, "s", json!({ "decision": "allow" })).0.is_err());
    }

    #[test]
    fn what_it_leaves_to_the_user_is_answered_in_its_own_page() {
        let (mut shell, lead, worker) = at_work();
        asks(&mut shell, &worker, command("a1"));
        let leave = json!({ "session": worker, "request": "a1", "decision": "user", "reason": "This one pushes" });
        let (said, actions) = calls(&mut shell, &lead, "settle_request", &leave);
        assert!(said.is_ok() && actions.iter().any(|action| matches!(action, Action::Notify { .. })));
        match shell.facing() {
            Some(Facing::Ask { session, ask, passed: Some((title, said)) }) => {
                assert_eq!((session.as_str(), ask.id.as_str()), (worker.as_str(), "a1"));
                assert_eq!((title.as_str(), said.as_str()), ("Parser", "This one pushes"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(shell.lead_counts(&lead), (1, 1));
        let allow = json!({ "session": worker, "request": "a1", "decision": "allow" });
        assert!(calls(&mut shell, &lead, "settle_request", &allow).0.is_err(), "the lead cannot take it back");
        let mut actions = Vec::new();
        shell.decide(Verdict::Allow, &mut actions);
        assert!(matches!(decided(&actions, &worker).as_slice(), [Verdict::Allow]));
        assert!(shell.facing().is_none() && shell.lead_counts(&lead) == (1, 0));

        // Told in words instead, the lead passes the answer on.
        asks(&mut shell, &worker, command("a2"));
        let leave = json!({ "session": worker, "request": "a2", "decision": "user" });
        assert!(calls(&mut shell, &lead, "settle_request", &leave).0.is_ok());
        ends(&mut shell, &lead);
        shell.send("Yes, let it", false, Vec::new(), &mut Vec::new());
        let allow = json!({ "session": worker, "request": "a2", "decision": "allow" });
        let (said, actions) = calls(&mut shell, &lead, "settle_request", &allow);
        assert!(said.is_ok() && matches!(decided(&actions, &worker).as_slice(), [Verdict::Allow]));
        assert!(shell.threads[&lead].desk.cards.is_empty());

        // Answered in the session itself, it is off the lead's page too.
        asks(&mut shell, &worker, command("a3"));
        let leave = json!({ "session": worker, "request": "a3", "decision": "user" });
        assert!(calls(&mut shell, &lead, "settle_request", &leave).0.is_ok());
        shell.open_session(&worker, &mut Vec::new());
        shell.decide(Verdict::Allow, &mut Vec::new());
        assert_eq!(shell.lead_counts(&lead), (1, 0));
    }

    #[test]
    fn a_request_the_lead_forgets_is_the_users_when_its_turn_ends() {
        let (mut shell, lead, worker) = at_work();
        asks(&mut shell, &worker, command("a1"));
        // Told of it only by this turn's end: it is woken, and the request is still its own to settle.
        assert_eq!(sent(&ends(&mut shell, &lead)).len(), 1);
        assert!(shell.facing().is_none());
        // That turn ends without a word on it: the user is asked, and told.
        let actions = ends(&mut shell, &lead);
        assert!(actions.iter().any(|action| matches!(action, Action::Notify { .. })));
        assert!(matches!(shell.facing(), Some(Facing::Ask { ask, passed: Some(_), .. }) if ask.id == "a1"));
        // It stays one card, however many turns the lead has meanwhile.
        shell.send("How is it going?", false, Vec::new(), &mut Vec::new());
        ends(&mut shell, &lead);
        assert_eq!(shell.threads[&lead].desk.cards.len(), 1);
    }

    #[test]
    fn a_lead_the_user_stops_stays_so_and_its_sessions_ask_the_user() {
        let (mut shell, lead, worker) = at_work();
        asks(&mut shell, &worker, command("a1"));
        shell.stop(&mut Vec::new());
        let actions = ends(&mut shell, &lead);
        assert!(sent(&actions).is_empty(), "stopped, it is not woken");
        assert!(matches!(shell.facing(), Some(Facing::Ask { ask, .. }) if ask.id == "a1"));
        shell.decide(Verdict::Allow, &mut Vec::new());
        asks(&mut shell, &worker, command("a2"));
        assert!(matches!(shell.facing(), Some(Facing::Ask { ask, .. }) if ask.id == "a2"), "nor told of the next");
        shell.decide(Verdict::Allow, &mut Vec::new());
        assert!(sent(&ends(&mut shell, &worker)).is_empty());
        assert_eq!((shell.news_waits(&lead), shell.lead_counts(&lead)), (1, (0, 1)));
        // Let go on, it is told; written to, it would have been with that.
        let mut actions = Vec::new();
        shell.go_on_with_news(&lead, &mut actions);
        assert!(matches!(sent(&actions).as_slice(), [(to, Sender::App, ..)] if *to == lead));
        assert_eq!(shell.news_waits(&lead), 0);
    }

    #[test]
    fn news_reaches_the_lead_with_the_users_next_message_too() {
        let (mut shell, lead, worker) = at_work();
        shell.stop(&mut Vec::new());
        ends(&mut shell, &lead);
        ends(&mut shell, &worker);
        let mut actions = Vec::new();
        shell.send("Go on", false, Vec::new(), &mut actions);
        let went = sent(&actions);
        assert!(
            matches!(went.as_slice(), [(_, Sender::User, words, note)] if words == "Go on" && note.contains("finished"))
        );
        assert!(sent(&ends(&mut shell, &lead)).is_empty(), "it is not told twice");
    }

    #[test]
    fn what_the_user_does_to_a_session_is_told_but_wakes_nobody() {
        let (mut shell, lead, worker) = at_work();
        ends(&mut shell, &lead);
        shell.open_session(&worker, &mut Vec::new());
        shell.stop(&mut Vec::new());
        assert!(sent(&ends(&mut shell, &worker)).is_empty());
        shell.open_session(&lead, &mut Vec::new());
        let mut actions = Vec::new();
        shell.send("And now?", false, Vec::new(), &mut actions);
        assert!(sent(&actions)[0].3.contains("The user stopped it"));
        // What the lead stops itself is no news to it.
        let (_, actions) = calls(&mut shell, &lead, "message_session", &json!({ "session": worker, "text": "Go on" }));
        assert_eq!(sent(&actions).len(), 1);
        let (_, actions) = calls(&mut shell, &lead, "stop_session", &json!({ "session": worker }));
        assert!(actions.iter().any(|action| matches!(action, Action::Stop(stopped) if *stopped == worker)));
        ends(&mut shell, &worker);
        assert!(shell.threads[&lead].desk.news.is_empty());
        // Deleted, it is gone from the lead's hands, and its room is free.
        shell.delete_session(&worker, false, &mut Vec::new());
        assert!(shell.workers(&lead).is_empty() && shell.room(&lead) == 3);
        assert!(calls(&mut shell, &lead, "message_session", &json!({ "session": worker, "text": "Hi" })).0.is_err());
    }

    /// Has the shell know an Antigravity account: its id.
    fn hands_on_account(shell: &mut Shell) -> String {
        shell.config.connections.push(Connection::antigravity("Google"));
        shell.config.connections.last().expect("one").id.clone()
    }

    /// The usage limit of its account stops the turn of `session`.
    fn runs_out(shell: &mut Shell, session: &str) -> Vec<Action> {
        let mut actions = Vec::new();
        shell.agent_event(session, AgentEvent::LimitReached, &mut actions);
        let problem = Some("You've hit your limit".to_owned());
        shell.agent_event(session, AgentEvent::TurnEnded { problem }, &mut actions);
        actions
    }

    #[test]
    fn a_session_stopped_and_sent_on_is_news_when_it_is_done() {
        let (mut shell, lead, worker) = at_work();
        calls(&mut shell, &lead, "stop_session", &json!({ "session": worker })).0.expect("done");
        calls(&mut shell, &lead, "message_session", &json!({ "session": worker, "text": "The other way" }))
            .0
            .expect("done");
        let went = sent(&ends(&mut shell, &worker));
        assert!(matches!(went.as_slice(), [(_, Sender::Lead, words, _)] if words == "The other way"));
        ends(&mut shell, &lead);
        let woken = sent(&ends(&mut shell, &worker));
        assert!(matches!(woken.as_slice(), [(to, _, _, note)] if *to == lead && note.contains("finished")));
    }

    #[test]
    fn requests_of_two_sessions_with_one_id_are_two() {
        let (mut shell, lead, first) = at_work();
        let second = starts(&mut shell, &lead, "Docs");
        asks(&mut shell, &first, command("1"));
        asks(&mut shell, &second, command("1"));
        assert_eq!(shell.threads[&lead].desk.news.len(), 2);
        let leave = json!({ "session": first, "request": "1", "decision": "user" });
        assert!(calls(&mut shell, &lead, "settle_request", &leave).0.is_ok());
        assert_eq!(shell.threads[&lead].desk.news.len(), 1, "the other is still to be told");
        let left = shell.threads[&lead].desk.left_to_user();
        let stand = |id: &str| shell.worker(id, &left).expect("one").stand;
        assert_eq!((stand(&first), stand(&second)), (Stand::AsksUser, Stand::Asks));
        let allow = json!({ "session": second, "request": "1", "decision": "allow" });
        let (said, actions) = calls(&mut shell, &lead, "settle_request", &allow);
        assert!(said.is_ok() && decided(&actions, &second).len() == 1 && decided(&actions, &first).is_empty());
        assert!(matches!(shell.facing(), Some(Facing::Ask { session, .. }) if session == first));
    }

    #[test]
    fn a_lead_that_was_stopped_stays_stopped_while_the_user_is_elsewhere() {
        let (mut shell, lead, worker) = at_work();
        shell.stop(&mut Vec::new());
        ends(&mut shell, &lead);
        shell.open_session("one", &mut Vec::new());
        let much_later = unix_now() + 7 * 24 * 60 * 60;
        for thread in shell.threads.values_mut() {
            thread.live = false;
        }
        shell.unload(much_later, &mut Vec::new());
        assert!(sent(&ends(&mut shell, &worker)).is_empty());
        assert_eq!(shell.news_waits(&lead), 1);
    }

    #[test]
    fn a_command_goes_to_the_lead_as_it_is_and_the_news_after_it() {
        let (mut shell, lead, worker) = at_work();
        shell.stop(&mut Vec::new());
        ends(&mut shell, &lead);
        ends(&mut shell, &worker);
        let mut actions = Vec::new();
        shell.send("/compact", false, Vec::new(), &mut actions);
        assert!(
            matches!(sent(&actions).as_slice(), [(_, Sender::User, words, note)] if words == "/compact" && note.is_empty())
        );
        let woken = sent(&ends(&mut shell, &lead));
        assert!(matches!(woken.as_slice(), [(_, Sender::App, _, note)] if note.contains("finished")));
    }

    #[test]
    fn what_is_asked_while_the_lead_cannot_answer_is_the_users() {
        // Its process ended with a message of the user's unread: that goes first, when they say so.
        let (mut shell, lead, worker) = at_work();
        shell.send("And the docs", false, Vec::new(), &mut Vec::new());
        shell.agent_event(&lead, AgentEvent::Disconnected(None), &mut Vec::new());
        asks(&mut shell, &worker, command("a1"));
        assert!(matches!(shell.facing(), Some(Facing::Ask { ask, .. }) if ask.id == "a1"));
        shell.decide(Verdict::Allow, &mut Vec::new());
        assert!(sent(&ends(&mut shell, &worker)).is_empty());
        assert_eq!(shell.news_waits(&lead), 1);
        let mut actions = Vec::new();
        shell.go_on_with_news(&lead, &mut actions);
        assert!(
            matches!(sent(&actions).as_slice(), [(_, Sender::User, words, note)] if words == "And the docs" && note.contains("finished"))
        );

        // Signed out, also where the lead was not told yet.
        let (mut shell, lead, worker) = at_work();
        ends(&mut shell, &lead);
        shell.claude_info(Connection::CLAUDE_AGENT, Ok(atroxabot_core::ClaudeInfo::default()));
        asks(&mut shell, &worker, command("a1"));
        assert!(matches!(shell.facing(), Some(Facing::Ask { ask, .. }) if ask.id == "a1"));
        assert!(shell.notices.is_empty(), "said once the user has it go on, not by itself");
        shell.decide(Verdict::Allow, &mut Vec::new());
        ends(&mut shell, &worker);
        assert_eq!(shell.news_waits(&lead), 1);
        shell.go_on_with_news(&lead, &mut Vec::new());
        assert!(shell.notices.iter().any(|notice| notice.contains("not signed in")));
        assert_eq!(shell.news_waits(&lead), 1, "and what it was to be told is kept");

        // Out of usage, and told to stop there: news would start turns that are refused.
        let (mut shell, lead, worker) = at_work();
        shell.config.out_of_limits = Some("stop".into());
        asks(&mut shell, &worker, command("a1"));
        assert!(sent(&runs_out(&mut shell, &lead)).is_empty());
        assert!(matches!(shell.facing(), Some(Facing::Ask { ask, .. }) if ask.id == "a1"));
        shell.decide(Verdict::Allow, &mut Vec::new());
        assert!(sent(&ends(&mut shell, &worker)).is_empty());
        assert_eq!(shell.news_waits(&lead), 1);

        // Told not to wait for the limit, it is stopped too.
        let (mut shell, lead, worker) = at_work();
        runs_out(&mut shell, &lead);
        assert!(shell.threads[&lead].resume.is_some());
        shell.cancel_resume(&lead);
        assert!(sent(&ends(&mut shell, &worker)).is_empty());
        assert_eq!(shell.news_waits(&lead), 1);
    }

    #[test]
    fn one_that_cannot_start_stands_in_no_others_way() {
        let (mut shell, lead, worker) = at_work();
        shell.config.lead_at_once = Some(1);
        let (first, second) = (starts(&mut shell, &lead, "Docs"), starts(&mut shell, &lead, "Tests"));
        let provider = hands_on_account(&mut shell);
        if let Some(thread) = shell.threads.get_mut(&first) {
            thread.session.provider.clone_from(&provider);
        }
        let went = sent(&ends(&mut shell, &worker));
        assert!(went.iter().any(|one| one.0 == second) && !went.iter().any(|one| one.0 == first), "{went:?}");
        assert!(
            calls(&mut shell, &lead, "list_sessions", &json!({})).0.is_ok_and(|said| said.contains("cannot start"))
        );
        // One that waits for its usage limit leaves its room meanwhile.
        let third = starts(&mut shell, &lead, "Notes");
        assert!(!shell.threads[&third].busy);
        assert!(sent(&runs_out(&mut shell, &second)).iter().any(|one| one.0 == third));
        assert!(shell.threads[&second].resume.is_some());
    }

    #[test]
    fn a_session_moved_to_a_provider_that_wants_a_person_is_the_users() {
        let (mut shell, lead, worker) = at_work();
        let provider = hands_on_account(&mut shell);
        calls(&mut shell, &lead, "message_session", &json!({ "session": worker, "text": "Then the docs" }))
            .0
            .expect("done");
        shell.open_session(&worker, &mut Vec::new());
        shell.swap_provider(&provider, &mut Vec::new());
        assert!(shell.steered(&worker).is_none() && shell.threads[&worker].follow_ups.is_empty());

        // The other way round, a turn still runs where only the user's words go: the lead's wait for its end.
        let (mut shell, lead, worker) = at_work();
        let provider = hands_on_account(&mut shell);
        if let Some(thread) = shell.threads.get_mut(&worker) {
            thread.sent_on = provider;
        }
        calls(&mut shell, &lead, "message_session", &json!({ "session": worker, "text": "Then the docs" }))
            .0
            .expect("done");
        let mut actions = Vec::new();
        shell.hurry(&worker, &mut actions);
        assert!(!actions.iter().any(|action| matches!(action, Action::FollowUp { .. })));
    }

    #[test]
    fn a_no_to_nothing_leaves_what_the_user_was_writing() {
        let (mut shell, lead, worker) = at_work();
        asks(&mut shell, &worker, command("a1"));
        let leave = json!({ "session": worker, "request": "a1", "decision": "user" });
        assert!(calls(&mut shell, &lead, "settle_request", &leave).0.is_ok());
        ends(&mut shell, &lead);
        // Its turn ended, and the request with it: the card stands for nothing now.
        if let Some(thread) = shell.threads.get_mut(&worker) {
            thread.asks.clear();
        }
        shell.composer.editor.insert("Then the docs");
        assert!(!shell.facing_lead());
        shell.answer_lead(false, false, &mut Vec::new());
        assert_eq!(shell.composer.editor.text(), "Then the docs");
    }

    #[test]
    fn what_is_deleted_starts_nothing_and_asks_nothing() {
        let (mut shell, lead, _) = at_work();
        for title in ["Docs", "Tests", "Notes", "Site"] {
            starts(&mut shell, &lead, title);
        }
        calls(&mut shell, &lead, lead::ACCESS, &json!({ "session": "one", "why": "To finish it" })).0.expect("done");
        assert!(shell.facing_lead());
        shell.delete_session("one", false, &mut Vec::new());
        assert!(!shell.facing_lead() && shell.facing().is_none());
        assert!(shell.threads[&lead].desk.news.iter().any(|news| news.id == "one"), "it is told");
        let agent = shell.agent.clone().expect("Scout");
        // The ones at work stand over the ones that wait, as the user may have dragged them.
        shell.sessions.reverse();
        let mut actions = Vec::new();
        shell.delete_agent(&agent, &mut actions);
        assert!(sent(&actions).is_empty(), "nothing starts on its way out");
    }

    #[test]
    fn a_provider_that_wants_a_person_is_only_read() {
        let (mut shell, lead) = begun();
        let provider = hands_on_account(&mut shell);
        for known in shell.sessions.iter_mut().filter(|known| known.id == "one") {
            known.provider.clone_from(&provider);
        }
        let (said, _) = calls(&mut shell, &lead, lead::ACCESS, &json!({ "session": "one", "why": "To finish it" }));
        assert!(said.is_err() && shell.facing().is_none());
        shell.give_to_lead("one", &mut Vec::new());
        assert!(shell.steered("one").is_none());
        // Nor does a lead run on one: its sessions ask the user, and news does not wake it.
        if let Some(thread) = shell.threads.get_mut(&lead) {
            thread.session.provider.clone_from(&provider);
        }
        assert!(!shell.lead_can(&lead));
        let (said, _) = calls(&mut shell, &lead, lead::START, &json!({ "title": "Docs", "brief": "Write them" }));
        assert!(said.is_err());
    }

    #[test]
    fn a_session_is_the_users_again_when_they_say_so_or_the_lead_is_done_with_it() {
        let (mut shell, lead, worker) = at_work();
        let back = json!({ "session": worker });
        let (said, _) = calls(&mut shell, &lead, lead::RELEASE, &back);
        assert!(said.is_err_and(|why| why.contains("at work")), "nothing is left half done");
        ends(&mut shell, &worker);
        let (said, _) = calls(&mut shell, &lead, lead::RELEASE, &back);
        assert!(said.is_ok() && shell.steered(&worker).is_none() && shell.workers(&lead).is_empty());
        let (said, _) = calls(&mut shell, &lead, lead::RELEASE, &back);
        assert!(said.is_ok_and(|said| said.contains("already")));
        assert!(shell.threads[&worker].session.led.is_none(), "it keeps no mark of a lead");

        // The user takes one back without a word: it leaves the lead's list, and works on.
        let taken = starts(&mut shell, &lead, "Docs");
        shell.take_back(&taken, &mut Vec::new());
        assert!(shell.threads[&taken].busy && shell.workers(&lead).is_empty());
        shell.give_to_lead(&taken, &mut Vec::new());
        assert_eq!(shell.workers(&lead).len(), 1);
    }

    #[test]
    fn a_session_starts_where_the_user_works_and_elsewhere_only_on_their_yes() {
        let (mut shell, lead, _) = at_work();
        let used = std::env::temp_dir();
        let elsewhere = used.parent().expect("a folder over it").display().to_string();
        let ask = |folder: &str| json!({ "title": "Parser", "brief": "Do it.", "folder": folder });
        // It may start sessions unasked, where the user works. Another folder they see first, also of an agent
        // that may do all else by itself.
        shell.agents[0].autonomy = Autonomy::Full;
        let (said, _) = calls(&mut shell, &lead, lead::START, &ask(&used.display().to_string()));
        assert!(said.is_ok_and(|said| said.starts_with("It is at work")) && shell.facing().is_none());
        let (said, _) = calls(&mut shell, &lead, lead::START, &ask(&elsewhere));
        assert!(said.is_ok_and(|said| said.contains("go-ahead")));
        assert!(matches!(shell.facing(), Some(Facing::Start(new)) if new[0].workdir == elsewhere));
        // Which of two is the lead's to say, and it is told which there are.
        shell.config.use_folder(&elsewhere);
        let (said, _) = calls(&mut shell, &lead, lead::START, &json!({ "title": "Docs", "brief": "Do it." }));
        assert!(said.is_err_and(|why| why.contains("folder") && why.contains(&elsewhere)));
    }

    #[test]
    fn a_lead_has_no_folder_and_reads_where_the_user_works() {
        let (mut shell, lead, worker) = at_work();
        let folder = std::env::temp_dir().display().to_string();
        let own = &shell.threads[&lead].session;
        assert!(own.workdir.is_empty() && own.worktree.is_none());
        assert_eq!(own.folder(), lead::desk());
        assert!(own.reach.iter().any(|reach| notes::key(reach) == notes::key(&folder)), "{:?}", own.reach);
        assert_eq!(shell.threads[&worker].session.workdir, folder, "its session has one");
        shell.set_folder(&folder, &mut Vec::new());
        assert!(shell.threads[&lead].session.workdir.is_empty());
        // The folder the user had in hand is there again for their next session.
        let agent = shell.agent.clone();
        if let Some(agent) = shell.agents.iter_mut().find(|one| Some(&one.id) == agent.as_ref()) {
            agent.workdir.clone_from(&folder);
        }
        shell.open_lead(&mut Vec::new());
        shell.new_session();
        assert!(!shell.on_lead());
        shell.send("Something of my own", false, Vec::new(), &mut Vec::new());
        let own = shell.current.clone().expect("a session");
        assert_eq!(shell.threads[&own].session.workdir, folder);
    }

    #[test]
    fn a_row_says_what_a_session_runs_on() {
        let (mut shell, lead, worker) = at_work();
        let mine = shell.workers(&lead).remove(0);
        assert_eq!(mine.provider.map(|one| one.id).as_deref(), Some(Connection::CLAUDE_AGENT));
        // Its own choice, not the lead's.
        if let Some(thread) = shell.threads.get_mut(&worker) {
            (thread.session.provider, thread.session.model) = ("gone".into(), "some-model".into());
        }
        let provider = shell.workers(&lead).remove(0).provider.map(|one| one.id);
        assert_eq!(provider.as_deref(), Some(Connection::CLAUDE_AGENT), "one that is gone: the agent's");
    }

    #[test]
    fn after_the_app_started_again_the_lead_is_told_once() {
        let agent = Agent::new("Scout");
        let mut lead = Session::new(&agent.id);
        lead.lead = Some(Lead::default());
        lead.told(Sender::User, "Fix it", "");
        let mut worker = Session::new(&agent.id);
        worker.led = Some(Led { by: lead.id.clone(), waiting: "Do the docs".into(), ..Led::default() });
        let known = vec![worker.summary(), lead.summary()];
        let mut shell = Shell::new(Config::default(), vec![agent], known);
        signed_in(&mut shell);
        let id = lead.id.clone();
        let mut actions = Vec::new();
        shell.open_session(&id, &mut actions);
        shell.session_loaded(&id, Ok(lead), &mut actions);
        assert!(sent(&actions).is_empty(), "nothing starts because the app was opened");
        assert_eq!(shell.workers(&id)[0].stand, Stand::Waits);
        let mut actions = Vec::new();
        shell.send("Go on", false, Vec::new(), &mut actions);
        assert!(sent(&actions)[0].3.contains("started again"));
        ends(&mut shell, &id);
        let mut actions = Vec::new();
        shell.send("And?", false, Vec::new(), &mut actions);
        assert!(!sent(&actions)[0].3.contains("started again"));
    }
}
