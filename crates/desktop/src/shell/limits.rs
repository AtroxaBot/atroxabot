//! What happens when an account's usage limit stops a turn (Settings,
//! Providers, "When an account runs out"): the session waits for the limit
//! to lift and goes on by itself, goes on at once with another account of
//! the same kind that has usage left (and, where there is none, waits as
//! well: for the first limit to lift, its own account's too), or stops there.
//!
//! A session goes on only while the user leaves it be. Whatever they do with
//! it first (send something, switch its provider, clear it, delete
//! it, or cancel the wait in the tray above the message box) is what happens
//! instead. A session that keeps running into the limit stops trying after
//! a few turns. The wait lives in memory: it ends with the app.

use atroxabot_core::{Agent, Connection, ConnectionKind, LimitWindow, Limits, unix_now};

use super::widgets::{self, tray_button};
use super::{Account, Shell, until};
use crate::app::Action;
use crate::paint::{Painter, Rect};
use crate::theme;
use crate::ui::{Ui, icon, icon_button, id};

/// How long a session waits when the provider did not say when the limit lifts, in seconds.
const RETRY: u64 = 15 * 60;
/// How long after the limit lifts the session goes on: clocks differ a little.
const GRACE: u64 = 60;
/// Most turns in a row the limit may stop before the session stops trying.
const TRIES: u32 = 5;

/// What the agent is told when it goes on after the limit stopped it.
pub(super) const GO_ON: &str = "(A usage limit stopped you part way through. It has lifted now: carry on with \
    what you were doing, from where you left off.)";

/// What happens when an account's usage limit stops a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutOfLimits {
    /// The session goes on by itself once the limit lifts.
    Wait,
    /// It goes on at once with another account of the same kind that has usage left.
    Switch,
    /// It stops until the user sends something.
    Stop,
}

impl OutOfLimits {
    /// Every choice, the default first.
    pub const ALL: [Self; 3] = [Self::Wait, Self::Switch, Self::Stop];

    /// What the config calls it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Wait => "wait",
            Self::Switch => "switch",
            Self::Stop => "stop",
        }
    }

    /// The one saved as `key`; waiting if none is.
    pub fn from_key(key: Option<&str>) -> Self {
        Self::ALL.into_iter().find(|choice| Some(choice.key()) == key).unwrap_or(Self::Wait)
    }

    /// Its name in the settings.
    pub fn label(self) -> &'static str {
        match self {
            Self::Wait => "Wait for limit refill",
            Self::Switch => "Continue using different account",
            Self::Stop => "Stop",
        }
    }

    /// What it does, in a line.
    pub fn detail(self) -> &'static str {
        match self {
            Self::Wait => "The session goes on by itself once the limit lifts.",
            Self::Switch => "It goes on with another account, or when the limit lifts.",
            Self::Stop => "It stops until you send something.",
        }
    }
}

/// A session the usage limit stopped, waiting to go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Resume {
    /// When it goes on, in Unix seconds.
    pub at: u64,
    /// It could have gone on at once with another account of its kind, and none had usage left.
    pub all_out: bool,
}

impl Shell {
    /// What the settings say happens when a usage limit stops a turn.
    pub(super) fn out_of_limits(&self) -> OutOfLimits {
        OutOfLimits::from_key(self.config.out_of_limits.as_deref())
    }

    /// Whether a person has to send every message of a session on the
    /// provider `connection`: an Antigravity account, by the app's reading of Google's terms
    /// ("What Google's terms allow" in `docs/ACCOUNTS.md`), and a Grok Build
    /// account, held to the same until xAI's terms say otherwise ("What xAI's
    /// terms allow" there). Such a session never goes on by itself after a usage limit,
    /// and never changes accounts by itself: it stops there, and the user
    /// sends it on or moves it.
    pub(super) fn hands_on(&self, connection: &str) -> bool {
        self.config.connection(connection).is_some_and(|connection| connection.kind.is_hands_on())
    }

    /// Whether the providers `a` and `b` offer the same models: they are
    /// one, or two accounts (or Anthropic keys) of the same kind.
    pub(super) fn kin(&self, a: &str, b: &str) -> bool {
        if a == b {
            return true;
        }
        let kind = |id: &str| self.config.connection(id).map(|connection| connection.kind);
        matches!((kind(a), kind(b)), (Some(a), Some(b)) if a == b && a != ConnectionKind::OpenAi)
    }

    /// Gives `agent` the provider, model and effort `session` keeps, while
    /// its provider exists: a session thinks through its own.
    pub(super) fn apply_choice(&self, session: &atroxabot_core::Session, agent: &mut Agent) {
        session.apply_choice(agent, self.config.connection(&session.provider).is_some());
    }

    /// The agent of `session` as the session thinks with it.
    pub(super) fn agent_of(&self, session: &str) -> Option<Agent> {
        let thread = self.threads.get(session)?;
        let mut agent = self.agents.iter().find(|agent| agent.id == thread.session.agent)?.clone();
        self.apply_choice(&thread.session, &mut agent);
        Some(agent)
    }

    /// The model `chosen` stands for on `from`, by its full name, as the
    /// value `to` lists it by: an account's default is its own (one plan's
    /// is Opus, another's Sonnet, or what `/model` set in it), and Claude
    /// Code lists a model by an alias (`default`, `opus`). Empty for `to`'s
    /// default when that is the same model, and when `to` does not offer it.
    fn same_model(&self, from: &str, chosen: &str, to: &str) -> String {
        let (Some(from), Some(to)) = (self.config.connection(from), self.config.connection(to)) else {
            return String::new();
        };
        let offered = self.model_choices(&to);
        if self.model_choices(&from).is_empty() {
            // What `from` stood for is not known: a model picked by name goes along by it.
            let listed = offered.is_empty() || offered.iter().any(|choice| choice.value == chosen);
            return if listed { chosen.to_owned() } else { String::new() };
        }
        let wanted = self.full_name(&from, &self.model_in_use(&from, chosen).value);
        if offered.is_empty() {
            // `to`'s list is not in: its default may be another model, so it is named in full.
            return if chosen.is_empty() { wanted } else { chosen.to_owned() };
        }
        match offered.iter().position(|choice| self.full_name(&to, &choice.value) == wanted) {
            Some(0) => String::new(),
            Some(at) => offered[at].value.clone(),
            // Not by its full name: by the name it was picked by, or else `to`'s default.
            None if offered.iter().skip(1).any(|choice| choice.value == chosen) => chosen.to_owned(),
            None => String::new(),
        }
    }

    /// The full name of the model `value` on `connection`: what Claude Code
    /// resolves an alias to, the value itself elsewhere.
    pub(super) fn full_name(&self, connection: &Connection, value: &str) -> String {
        if connection.kind == ConnectionKind::ClaudeAgent
            && let Some(Account::Ready(info)) = self.claude.get(&connection.id)
            && let Some(model) = info.models.iter().find(|model| model.value == value && !model.resolved.is_empty())
        {
            return model.resolved.clone();
        }
        value.to_owned()
    }

    /// The model a Claude account is told to answer with when `chosen` is
    /// picked: the one the message box shows, by a name Claude Code cannot
    /// take for another. Left without one, it answers with what its own
    /// settings name (`/model` in a terminal, `ANTHROPIC_MODEL`), which the
    /// box cannot see, and `default` may be read the same way: the default
    /// is named by another alias Claude Code lists for the same model
    /// (`opus`), or else in full. Unchanged while its list is not in.
    pub(super) fn claude_model(&self, connection: &Connection, chosen: &str) -> String {
        let Some(Account::Ready(info)) = self.claude.get(&connection.id) else { return chosen.to_owned() };
        let value = if chosen.is_empty() {
            match self.model_choices(connection).into_iter().next() {
                Some(first) => first.value,
                None => return String::new(),
            }
        } else {
            chosen.to_owned()
        };
        if value != "default" {
            return value;
        }
        let resolved = info.models.iter().find(|model| model.value == value).map(|model| model.resolved.as_str());
        let Some(resolved) = resolved.filter(|resolved| !resolved.is_empty()) else { return value };
        let alias = info.models.iter().find(|model| model.value != value && model.resolved == resolved);
        alias.map_or_else(|| resolved.to_owned(), |model| model.value.clone())
    }

    /// `agent` on the provider `to`. Its model goes along where `to`
    /// offers it (from one Claude account to another), also when it was
    /// its provider's default ([`Shell::same_model`]), and its effort goes
    /// along always: also one the user never picked, which was its model's
    /// usual one, and also when `to` gives it another model. A model that
    /// does not take that effort thinks at its own ([`Shell::effort_in_use`]).
    pub(super) fn moved(&self, mut agent: Agent, to: &str) -> Agent {
        if agent.effort.is_empty()
            && let Some(from) = self.config.connection(&agent.connection)
            && !self.model_choices(&from).is_empty()
        {
            let model = self.model_in_use(&from, &agent.model);
            agent.effort = Self::effort_in_use(from.kind, &model, "");
        }
        let from = std::mem::replace(&mut agent.connection, to.to_owned());
        agent.model = if self.kin(&from, to) {
            self.same_model(&from, &agent.model, to)
        } else {
            // Another provider has other models: its default, until one is picked.
            String::new()
        };
        agent
    }

    /// The provider menu of the top bar: the open session thinks through
    /// `to` from now on, and so do the sessions its agent starts next. The
    /// agent's other sessions stay where each was left.
    pub(super) fn swap_provider(&mut self, to: &str, actions: &mut Vec<Action>) {
        let Some(agent) = self.agent_in_use().filter(|agent| agent.connection != to) else { return };
        if self.loading() {
            return;
        }
        // The user chose where it goes on: it waits for no limit to lift any more.
        if let Some(session) = self.current.clone() {
            self.cancel_resume(&session);
        }
        let agent = self.moved(agent, to);
        if let Some(connection) = self.config.connection(to) {
            self.want_models(&connection, actions);
        }
        // Where only the user may write, the session is theirs: its lead cannot steer it there.
        if let Some(session) = self.current.clone().filter(|_| self.hands_on(to)) {
            self.take_back(&session, actions);
        }
        self.choose_thinking(agent, actions);
    }

    /// Moves `session` to the account `to` by itself, the one it ran on
    /// being out of usage. The sessions its agent starts next go there too,
    /// if they would have started on the account that ran out.
    fn take_over(&mut self, session: &str, to: &str, actions: &mut Vec<Action>) {
        let Some(agent) = self.agent_of(session) else { return };
        let from = agent.connection.clone();
        let moved = self.moved(agent, to);
        let Some(thread) = self.threads.get_mut(session) else { return };
        thread.session.keep_choice(&moved);
        actions.push(Action::SaveSession(Box::new(thread.session.clone())));
        let own = self.agents.iter().find(|own| own.id == moved.id && own.connection == from).cloned();
        if let Some(own) = own {
            let own = self.moved(own, to);
            self.store_agent(own, actions);
        }
    }

    /// Until when the account `account` is out of usage for `agent`, as far
    /// as is known: `None` while it has some, 0 when it ran out lately
    /// without saying until when. A model's own week that is full (Fable's,
    /// say) stops only that model: the account is not out for another.
    pub(super) fn out_until(&self, account: &str, agent: &Agent) -> Option<u64> {
        let limits = self.limits.get(account)?;
        out_for(limits, &self.model_on(agent, account), unix_now())
    }

    /// The model `agent` thinks with on the account `account`, by its full
    /// name in lowercase; empty while that is not known.
    fn model_on(&self, agent: &Agent, account: &str) -> String {
        let Some(connection) = self.config.connection(account) else { return String::new() };
        let chosen =
            if agent.connection == account { agent.model.clone() } else { self.moved(agent.clone(), account).model };
        let model = self.model_in_use(&connection, &chosen).value;
        self.full_name(&connection, &model).to_lowercase()
    }

    /// Whether the account `connection` is known to be signed in.
    pub(super) fn signed_in(&self, connection: &Connection) -> bool {
        match connection.kind {
            ConnectionKind::ClaudeAgent => {
                matches!(self.claude.get(&connection.id), Some(Account::Ready(info)) if !info.account.email.is_empty())
            }
            ConnectionKind::Codex => self.codex_signed_in(&connection.id),
            ConnectionKind::Antigravity | ConnectionKind::Grok => self.acp_signed_in(&connection.id),
            ConnectionKind::ClaudeApi | ConnectionKind::OpenAi => false,
        }
    }

    /// The accounts `agent` can go on with: its own, and the others of the
    /// same kind that are signed in. Its own always is one, also while who
    /// is signed in to it is not known (it was not asked yet, or does not
    /// say): the session ran on it, and waits for it where there is no other.
    fn kin_accounts(&self, agent: &Agent) -> Vec<Connection> {
        let Some(own) = self.config.connection(&agent.connection).filter(|own| own.kind.is_account()) else {
            return Vec::new();
        };
        let all = self.config.all_connections().into_iter();
        all.filter(|account| account.kind == own.kind && (account.id == own.id || self.signed_in(account))).collect()
    }

    /// The account `agent` can go on with now: its own while it has usage
    /// left, else another of the same kind that has, the least used first.
    fn fresh_account(&self, agent: &Agent) -> Option<String> {
        let now = unix_now();
        // How full its fullest window is that has not started over yet.
        let used = |id: &str| {
            let windows = self.limits.get(id).map(|limits| limits.windows.as_slice()).unwrap_or_default();
            windows.iter().filter(|w| w.resets == 0 || w.resets > now).map(|w| w.used).fold(0.0, f64::max)
        };
        let mut fresh: Vec<Connection> = self
            .kin_accounts(agent)
            .into_iter()
            .filter(|account| self.out_until(&account.id, agent).is_none())
            .collect();
        if fresh.iter().any(|account| account.id == agent.connection) {
            return Some(agent.connection.clone());
        }
        fresh.sort_by(|a, b| used(&a.id).total_cmp(&used(&b.id)));
        fresh.into_iter().next().map(|account| account.id)
    }

    /// The usage limit of the account it ran on stopped the turn of
    /// `session`, which has ended: what the settings say happens next.
    pub(super) fn limit_stopped(&mut self, session: &str, actions: &mut Vec<Action>) {
        let now = unix_now();
        let mode = self.out_of_limits();
        let Some(thread) = self.threads.get_mut(session) else { return };
        thread.tries += 1;
        let (tries, account) = (thread.tries, thread.session.account.clone());
        if account.is_empty() {
            return;
        }
        let Some(agent) = self.agent_of(session) else { return };
        // The account counts as out from now, even where its provider said nothing (more) of it. Which
        // window stopped it is not known, so it counts as out for every model.
        if self.out_until(&account, &agent).is_none() {
            let limits = self.limits.entry(account.clone()).or_default();
            (limits.status, limits.resets, limits.at) = ("rejected".to_owned(), 0, now);
            limits.kind.clear();
        }
        // It was moved to another provider while the turn ran: the user chose
        // where it goes on, so it goes on there at once, whatever the settings say.
        let moved = agent.connection != account && !self.hands_on(&agent.connection);
        if moved && self.out_until(&agent.connection, &agent).is_none() && tries <= TRIES {
            self.go_on(session, actions);
            return;
        }
        // An Antigravity or Grok account's is the user's to send on, whatever the settings say.
        if mode == OutOfLimits::Stop || self.hands_on(&agent.connection) {
            return;
        }
        if tries > TRIES {
            let title = self.threads.get(session).map(|thread| thread.session.title.clone()).unwrap_or_default();
            // Its name may be one that streamer mode keeps off the screen.
            let title = if self.config.streamer { "A session".to_owned() } else { format!("\"{title}\"") };
            self.notify(format!("{title} kept running into usage limits, so it no longer goes on by itself."));
            return;
        }
        if mode == OutOfLimits::Switch {
            if self.fresh_account(&agent).is_some() {
                self.go_on(session, actions);
                return;
            }
            // None has usage left: it goes on with the first one whose limit lifts, which is its
            // own where it is the only one.
            let lifts = self.kin_lifts(&agent);
            let others = self.kin_accounts(&agent).len() > 1;
            self.wait(session, lifts, others);
            return;
        }
        // It waits for the account it goes on with: the one it ran on, or the one it was moved to.
        let lifts = self.out_until(&agent.connection, &agent).into_iter().collect();
        self.wait(session, lifts, false);
    }

    /// When each account of the same kind as `agent`'s that is out of usage for it lifts.
    fn kin_lifts(&self, agent: &Agent) -> Vec<u64> {
        self.kin_accounts(agent).iter().filter_map(|account| self.out_until(&account.id, agent)).collect()
    }

    /// Has `session` go on at the earliest of `lifts` (Unix seconds; 0 for
    /// a limit that did not say), a little after it.
    fn wait(&mut self, session: &str, lifts: Vec<u64>, all_out: bool) {
        let now = unix_now();
        let at = lifts.into_iter().map(|lifts| if lifts > now { lifts + GRACE } else { now + RETRY }).min();
        if let Some(thread) = self.threads.get_mut(session) {
            thread.resume = Some(Resume { at: at.unwrap_or(now + RETRY), all_out });
        }
    }

    /// The limit that stopped `session` is behind it, or another account
    /// takes over: it goes on, with what the user sent meanwhile if anything.
    /// With "Continue using different account" it moves to an account that
    /// has usage left.
    pub(super) fn go_on(&mut self, session: &str, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session).filter(|thread| thread.loaded && !thread.busy) else {
            return;
        };
        thread.resume = None;
        let Some(agent) = self.agent_of(session) else { return };
        if self.out_of_limits() == OutOfLimits::Switch
            && let Some(fresh) = self.fresh_account(&agent)
            && fresh != agent.connection
        {
            self.take_over(session, &fresh, actions);
            // The other sessions waiting for the account it left go on with another too.
            let mut waiting: Vec<String> = (self.threads.iter())
                .filter(|(id, thread)| id.as_str() != session && thread.resume.is_some())
                .filter(|(id, _)| self.agent_of(id).is_some_and(|other| other.connection == agent.connection))
                .map(|(id, _)| id.clone())
                .collect();
            waiting.sort();
            for other in waiting {
                self.go_on(&other, actions);
            }
        }
        // What the user sent meanwhile goes with it; the agent is told why it goes on either way.
        self.going_on = true;
        if self.threads.get(session).is_some_and(|thread| !thread.follow_ups.is_empty()) {
            self.send_follow_ups(session, false, actions);
        } else {
            self.send_to(session, "", &[], (false, false), actions);
        }
        self.going_on = false;
    }

    /// The user takes `session` back: it no longer goes on by itself.
    pub(super) fn cancel_resume(&mut self, session: &str) {
        if let Some(thread) = self.threads.get_mut(session) {
            // A lead that is not to go on by itself is not woken by news either, until the user says so.
            thread.desk.halted |= thread.resume.take().is_some() && thread.session.lead.is_some();
            thread.tries = 0;
        }
    }

    /// Does what is due: sessions whose limit lifted go on, and processes left long enough are closed
    /// and conversations let go of (`warm.rs`). Call it on every frame and timer.
    pub fn tick(&mut self, actions: &mut Vec<Action>) {
        let now = unix_now();
        self.rest(now, actions);
        self.unload(now, actions);
        let mut due: Vec<String> = (self.threads.iter())
            .filter(|(_, thread)| thread.resume.as_ref().is_some_and(|resume| resume.at <= now))
            .map(|(id, _)| id.clone())
            .collect();
        due.sort();
        for session in due {
            self.resume_due(&session, actions);
        }
    }

    /// The time `session` waited for has come: it goes on, unless what is
    /// known now says its account is still out for longer.
    fn resume_due(&mut self, session: &str, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session) else { return };
        let Some(resume) = thread.resume.take() else { return };
        // The user started something there: it is theirs.
        if thread.busy {
            return;
        }
        let Some(agent) = self.agent_of(session) else { return };
        // Moved to an Antigravity or Grok account while it waited: only the user sends it on there.
        if self.hands_on(&agent.connection) {
            return;
        }
        let switching = self.out_of_limits() == OutOfLimits::Switch;
        if switching && self.fresh_account(&agent).is_some() {
            self.go_on(session, actions);
            return;
        }
        match self.out_until(&agent.connection, &agent) {
            Some(later) if later > unix_now() => {
                let lifts = if switching { self.kin_lifts(&agent) } else { vec![later] };
                self.wait(session, lifts, resume.all_out);
            }
            _ => self.go_on(session, actions),
        }
    }

    /// When something is due next, in Unix seconds: a session going on,
    /// a process or a conversation left long enough, or the open session's cache running
    /// out. The app wakes for it.
    pub fn next_wake(&self) -> Option<u64> {
        let resumes = self.threads.values().filter_map(|thread| thread.resume.as_ref().map(|resume| resume.at));
        resumes.chain(self.next_rest()).chain(self.next_unload()).chain(self.cache_turns()).min()
    }

    /// The open session's row in the tray above the message box while it
    /// waits for a limit to lift, ending at `bottom` in the column at `x`,
    /// `width` wide. Returns where it begins.
    pub(super) fn draw_resume(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, bottom, width): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let Some(session) = self.current.clone() else { return bottom };
        let Some(resume) = self.threads.get(&session).and_then(|thread| thread.resume.clone()) else { return bottom };
        let tray = Rect::new(x + 12.0, bottom - 42.0, width - 24.0, 42.0);
        widgets::tray(p, tray);
        let mid = tray.y + tray.h * 0.5;
        icon::draw(p, icon::HISTORY, (tray.x + 18.0, mid), 13.0, t.text_faint);
        let close = Rect::new(tray.right() - 34.0, mid - 13.0, 26.0, 26.0);
        if icon_button(p, ui, close, icon::X, true) {
            self.cancel_resume(&session);
        }
        let key = id(("resume-now", &session));
        let (now, clicked) = tray_button(p, ui, "Continue now", (close.x - 4.0, mid), t.text_faint, key);
        if clicked {
            self.go_on(&session, actions);
        }
        // When the limit lifts; it goes on a moment after.
        let when = until(unix_now(), resume.at.saturating_sub(GRACE));
        let said = if resume.all_out {
            format!("No account has usage left · goes on {when}")
        } else {
            format!("Goes on when the limit lifts · {when}")
        };
        let mut words = p.layout(&said, theme::SMALL, None);
        words.truncate(p.fonts, now - tray.x - 44.0);
        p.text(&words, tray.x + 34.0, mid - words.height() * 0.5, t.text_muted);
        tray.y - 8.0
    }
}

/// The models a window of a plan's limits counts alone, by the word each
/// family goes by in a model's name (`opus`, `fable`; `claude` and `gpt` for
/// Antigravity's "Claude and GPT"); none for a window of
/// the whole plan. Claude Code's own `/usage` calls
/// `seven_day_overage_included` the week of Fable, as the side panel does.
fn window_models(window: &LimitWindow) -> Vec<String> {
    let named = ["seven_day", "five_hour"].iter().any(|length| window.name.starts_with(length));
    let scoped = if !window.label.is_empty() && named {
        window.label.as_str()
    } else {
        match window.name.as_str() {
            "seven_day_overage_included" => "fable",
            // Not a model's: what apps signed in with the account use.
            "seven_day_oauth_apps" => "",
            name => name.strip_prefix("seven_day_").unwrap_or_default(),
        }
    };
    let family = |name: &str| name.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty()).map(str::to_lowercase);
    scoped.split(" and ").filter_map(family).collect()
}

/// Whether `window` stops `model`, a full model name in lowercase: one of
/// the whole plan stops every model, one of some models only those.
/// Every window stops a model that is not known (empty).
fn stops(window: &LimitWindow, model: &str) -> bool {
    let models = window_models(window);
    models.is_empty() || model.is_empty() || models.iter().any(|family| model.contains(family))
}

/// Until when an account whose limits are `limits` is out of usage for
/// `model` at `now`, as [`Shell::out_until`] says it.
fn out_for(limits: &Limits, model: &str, now: u64) -> Option<u64> {
    if limits.status != "rejected" {
        return None;
    }
    let full =
        (limits.windows.iter()).filter(|w| w.used >= 1.0 && w.resets > now && stops(w, model)).map(|w| w.resets).max();
    // Refused by another model's own week: only the windows that stop this model count.
    let by = (limits.windows.iter().find(|w| w.name == limits.kind).cloned())
        .unwrap_or_else(|| LimitWindow { name: limits.kind.clone(), ..LimitWindow::default() });
    if !limits.kind.is_empty() && !stops(&by, model) {
        return full;
    }
    match (limits.resets, full) {
        (resets, full) if resets > now => Some(resets.max(full.unwrap_or(0))),
        // Refused without a time: for a while it counts as out.
        (0, None) => (now < limits.at + RETRY).then_some(0),
        // Lifted, unless a window is still full.
        (_, full) => full,
    }
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{AgentEvent, ClaudeInfo, Config, Entry, LimitWindow, Limits};

    use super::*;
    use crate::shell::menu::Menu;

    /// The message box shows Opus for a session that never picked a model: Claude Code is named Opus, not
    /// left to its own settings, which may say Fable.
    #[test]
    fn a_claude_account_is_named_the_model_the_box_shows() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let own = Connection::claude_agent();
        assert_eq!(shell.claude_model(&own, ""), "", "nothing is known before Claude Code answers");
        let model = |value: &str, resolved: &str, description: &str| atroxabot_core::ClaudeModel {
            value: value.into(),
            resolved: resolved.into(),
            description: description.into(),
            ..atroxabot_core::ClaudeModel::default()
        };
        let mut info = ClaudeInfo {
            models: vec![
                model("default", "claude-opus-5-5", "Opus 5.5 · Best for everyday tasks"),
                model("opus", "claude-opus-5-5", "Opus 5.5 · For complex work"),
                model("fable", "claude-fable-5-2", "Fable 5.2 · For your toughest challenges"),
                model("claude-fable-5-1[1m]", "claude-fable-5-1", "Fable 5.1 · Most capable"),
            ],
            ..ClaudeInfo::default()
        };
        info.account.email = "me@example.com".into();
        shell.claude_info(&own.id, Ok(info.clone()));
        assert_eq!(shell.model_in_use(&own, "").label, "Opus 5.5");
        assert_eq!(shell.claude_model(&own, ""), "opus");
        assert_eq!(shell.claude_model(&own, "default"), "opus");
        assert_eq!(shell.claude_model(&own, "fable"), "fable");
        assert_eq!(shell.claude_model(&own, "claude-fable-5-1[1m]"), "claude-fable-5-1[1m]", "its context goes along");
        // With no other alias for the default, it is named in full.
        info.models.remove(1);
        let mut actions = Vec::new();
        shell.start(&mut actions);
        shell.claude_info(&own.id, Ok(info));
        assert_eq!(shell.claude_model(&own, ""), "claude-opus-5-5");
        // And that is what a message is sent with.
        shell.send("Fix the bug", false, Vec::new(), &mut actions);
        let named = actions.iter().rev().find_map(|a| match a {
            Action::Send { agent, .. } => Some(agent.model.clone()),
            _ => None,
        });
        assert_eq!(named.as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn the_choice_reads_back_and_waits_by_default() {
        for choice in OutOfLimits::ALL {
            assert_eq!(OutOfLimits::from_key(Some(choice.key())), choice);
        }
        assert_eq!(OutOfLimits::from_key(None), OutOfLimits::Wait);
        assert_eq!(OutOfLimits::from_key(Some("later")), OutOfLimits::Wait);
    }

    fn window(name: &str, used: f64, resets: u64) -> LimitWindow {
        LimitWindow { name: name.into(), used, resets, label: String::new() }
    }

    /// What an account reports once its 5 hours are used up, until `resets`.
    fn spent(resets: u64) -> Limits {
        Limits {
            at: unix_now(),
            status: "rejected".into(),
            resets,
            kind: String::new(),
            windows: vec![window("five_hour", 1.0, resets)],
        }
    }

    /// Two Claude accounts, both signed in, and a session at work on the
    /// first (with Opus at high effort) when the settings say `out`.
    fn two_accounts(out: OutOfLimits) -> (Shell, String, Vec<Action>) {
        let mut config = Config::default();
        config.connections.push(Connection {
            id: "work".into(),
            name: "Work".into(),
            config_dir: "/accounts/work".into(),
            ..Connection::claude_agent()
        });
        config.out_of_limits = Some(out.key().to_owned());
        let mut agent = Agent::new("Scout");
        (agent.model, agent.effort) = ("opus".into(), "high".into());
        let mut shell = Shell::new(config, vec![agent], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        for (id, email) in [(Connection::CLAUDE_AGENT, "me@example.com"), ("work", "me@work.example")] {
            let mut info = ClaudeInfo::default();
            info.account.email = email.into();
            shell.claude_info(id, Ok(info));
        }
        shell.send("Fix the bug", false, Vec::new(), &mut actions);
        let session = shell.current.clone().expect("a session");
        shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
        actions.clear();
        (shell, session, actions)
    }

    /// The account the turn runs on is refused until `resets`, and Claude Code ends the turn on it.
    fn run_out(shell: &mut Shell, session: &str, resets: u64, actions: &mut Vec<Action>) {
        shell.agent_event(session, AgentEvent::Limits(spent(resets)), actions);
        shell.agent_event(session, AgentEvent::ReplyStarted, actions);
        shell.agent_event(session, AgentEvent::Text("You've hit your limit · resets 7pm".into()), actions);
        shell.agent_event(session, AgentEvent::LimitReached, actions);
        let problem = Some("You've hit your limit · resets 7pm".to_owned());
        shell.agent_event(session, AgentEvent::TurnEnded { problem }, actions);
    }

    /// The texts of the messages sent.
    fn sent(actions: &[Action]) -> Vec<String> {
        let text = |action: &Action| match action {
            Action::Send { text, .. } => Some(text.clone()),
            _ => None,
        };
        actions.iter().filter_map(text).collect()
    }

    /// Time passes until the limit of `account` has lifted and the session's wait is over.
    fn lift(shell: &mut Shell, session: &str, account: &str) {
        let past = unix_now() - 10;
        let limits = shell.limits.get_mut(account).expect("limits");
        limits.resets = past;
        for window in &mut limits.windows {
            window.resets = past;
        }
        shell.threads.get_mut(session).and_then(|thread| thread.resume.as_mut()).expect("waiting").at = past;
    }

    #[test]
    fn a_session_waits_for_the_limit_and_goes_on_by_itself() {
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Wait);
        let resets = unix_now() + 3_600;
        run_out(&mut shell, &session, resets, &mut actions);
        assert!(sent(&actions).is_empty(), "nothing goes while the account is out");
        let resume = shell.threads[&session].resume.clone().expect("it waits");
        assert_eq!((resume.at, resume.all_out), (resets + GRACE, false));
        // The conversation and the tray say it: no card is put over the session for it.
        assert!(shell.notices.is_empty());
        assert_eq!(shell.next_wake(), Some(resets + GRACE), "the app wakes when it goes on");
        shell.tick(&mut actions);
        assert!(sent(&actions).is_empty(), "not yet");

        lift(&mut shell, &session, Connection::CLAUDE_AGENT);
        let before = shell.threads[&session].session.entries.len();
        shell.tick(&mut actions);
        let thread = &shell.threads[&session];
        assert_eq!(sent(&actions), [GO_ON], "the same account is only told to go on");
        assert!(thread.busy && thread.resume.is_none());
        // A line says so; nothing is put in the user's mouth.
        assert!(matches!(&thread.session.entries[before], Entry::Note { text } if text.contains("lifted")));
        assert!(!thread.session.entries.iter().skip(before).any(|entry| matches!(entry, Entry::User { .. })));
        assert_eq!(shell.next_wake(), None);
    }

    #[test]
    fn what_the_user_does_first_is_what_happens() {
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Wait);
        run_out(&mut shell, &session, unix_now() + 3_600, &mut actions);
        shell.send("Never mind, look at the tests", false, Vec::new(), &mut actions);
        assert_eq!(sent(&actions), ["Never mind, look at the tests"]);
        assert!(shell.threads[&session].resume.is_none());

        // Switching the agent's provider by hand takes the session back too.
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        run_out(&mut shell, &session, unix_now() + 3_600, &mut actions);
        assert!(shell.threads[&session].resume.is_some());
        shell.choose(Menu::Provider, "work", &mut actions);
        assert!(shell.threads[&session].resume.is_none(), "the user chose where it goes on");
        assert!(shell.notices.is_empty(), "no card says what the conversation says");
        // Its model and effort stay: the other account has the same ones.
        let agent = shell.agent_in_use().expect("agent");
        assert_eq!((agent.connection.as_str(), agent.model.as_str(), agent.effort.as_str()), ("work", "opus", "high"));
    }

    /// The models Claude Code lists for an account, by the name each is chosen by.
    fn lists(shell: &mut Shell, account: &str, models: &[&str]) {
        let models: Vec<(&str, &str)> = models.iter().map(|value| (*value, "")).collect();
        resolves(shell, account, &models);
    }

    #[test]
    fn the_effort_goes_along_to_another_account() {
        // The other account does not list the session's model (a smaller plan): it gets that account's
        // own, at the effort the user picked.
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Switch);
        lists(&mut shell, Connection::CLAUDE_AGENT, &["default", "opus"]);
        lists(&mut shell, "work", &["default", "haiku"]);
        run_out(&mut shell, &session, unix_now() + 3_600, &mut actions);
        let agent = shell.agent_in_use().expect("agent");
        assert_eq!((agent.connection.as_str(), agent.model.as_str(), agent.effort.as_str()), ("work", "", "high"));
        // By hand it is the same, back to where its model is listed.
        shell.choose(Menu::Model, "haiku", &mut actions);
        shell.choose(Menu::Provider, Connection::CLAUDE_AGENT, &mut actions);
        let agent = shell.agent_in_use().expect("agent");
        assert_eq!((agent.model.as_str(), agent.effort.as_str()), ("", "high"));

        // An effort never picked is its model's usual one (Sonnet's is high): it stays what it was, also
        // on a model whose usual one is another.
        let (mut shell, _, mut actions) = two_accounts(OutOfLimits::Wait);
        lists(&mut shell, Connection::CLAUDE_AGENT, &["sonnet", "opus"]);
        lists(&mut shell, "work", &["opus"]);
        let mut scout = shell.agent_in_use().expect("agent");
        (scout.model, scout.effort) = ("sonnet".into(), String::new());
        shell.choose_thinking(scout, &mut actions);
        shell.choose(Menu::Provider, "work", &mut actions);
        let agent = shell.agent_in_use().expect("agent");
        assert_eq!((agent.connection.as_str(), agent.model.as_str(), agent.effort.as_str()), ("work", "", "high"));
        // Before an account's models are known nothing is guessed: the effort stays unpicked.
        let (shell, _, _) = two_accounts(OutOfLimits::Wait);
        let unpicked = Agent { effort: String::new(), ..shell.agent_in_use().expect("agent") };
        assert_eq!(shell.moved(unpicked, "work").effort, "");
    }

    /// Claude Code's list for an account: each value with the model it stands for.
    fn resolves(shell: &mut Shell, account: &str, models: &[(&str, &str)]) {
        let mut info = ClaudeInfo::default();
        info.account.email = "me@example.com".into();
        info.models = models
            .iter()
            .map(|(value, resolved)| atroxabot_core::ClaudeModel {
                value: (*value).to_owned(),
                resolved: (*resolved).to_owned(),
                efforts: vec!["low".into(), "medium".into(), "high".into()],
                ..atroxabot_core::ClaudeModel::default()
            })
            .collect();
        shell.claude_info(account, Ok(info));
    }

    #[test]
    fn a_session_on_its_accounts_default_keeps_that_model_on_another() {
        const OPUS: &str = "claude-opus-5-5";
        const SONNET: &str = "claude-sonnet-5-5";
        // The first account's default is Opus, the other's Sonnet; the session never picked a model.
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Switch);
        resolves(&mut shell, Connection::CLAUDE_AGENT, &[("default", OPUS), ("sonnet", SONNET)]);
        resolves(&mut shell, "work", &[("default", SONNET), ("opus", OPUS)]);
        let mut scout = shell.agent_in_use().expect("agent");
        scout.model.clear();
        shell.choose_thinking(scout, &mut actions);
        let in_use = |shell: &Shell| {
            let agent = shell.agent_of(&session).expect("agent");
            (agent.connection, agent.model, agent.effort)
        };

        // Out of usage, it goes on with Opus on the other account, as it does when moved by hand.
        run_out(&mut shell, &session, unix_now() + 3_600, &mut actions);
        assert_eq!(in_use(&shell), ("work".into(), "opus".into(), "high".into()));
        shell.choose(Menu::Provider, Connection::CLAUDE_AGENT, &mut actions);
        assert_eq!(
            in_use(&shell),
            (Connection::CLAUDE_AGENT.into(), String::new(), "high".into()),
            "the default again"
        );
        // Sonnet, picked here, is the other's default: it goes there as that.
        shell.choose(Menu::Model, "sonnet", &mut actions);
        shell.choose(Menu::Provider, "work", &mut actions);
        assert_eq!(in_use(&shell), ("work".into(), String::new(), "high".into()));

        // Before the other account's models are in, the model goes by its full name, and the menu
        // shows it under its own once they are.
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Wait);
        resolves(&mut shell, Connection::CLAUDE_AGENT, &[("default", OPUS), ("sonnet", SONNET)]);
        let mut scout = shell.agent_in_use().expect("agent");
        scout.model.clear();
        shell.choose_thinking(scout, &mut actions);
        shell.claude.insert("work".into(), Account::Checking);
        shell.choose(Menu::Provider, "work", &mut actions);
        assert_eq!(shell.agent_of(&session).expect("agent").model, OPUS);
        resolves(&mut shell, "work", &[("default", SONNET), ("opus", OPUS)]);
        let work = shell.config.connection("work").expect("work");
        // The menu marks what `model_in_use` says.
        assert_eq!(shell.model_in_use(&work, OPUS).value, "opus");
    }

    #[test]
    fn what_was_sent_meanwhile_waits_and_goes_with_it() {
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Wait);
        shell.send("Also update the changelog", false, Vec::new(), &mut actions);
        run_out(&mut shell, &session, unix_now() + 600, &mut actions);
        assert!(sent(&actions).is_empty(), "it would only be refused");
        assert_eq!(shell.threads[&session].follow_ups.len(), 1, "it waits in the tray");
        lift(&mut shell, &session, Connection::CLAUDE_AGENT);
        shell.tick(&mut actions);
        let texts = sent(&actions);
        assert!(matches!(&texts[..], [text] if text.starts_with(GO_ON) && text.ends_with("Also update the changelog")));
        assert!(shell.threads[&session].follow_ups.is_empty());
    }

    #[test]
    fn a_session_moved_while_its_turn_ran_goes_on_with_the_account_chosen() {
        for mode in OutOfLimits::ALL {
            let (mut shell, session, mut actions) = two_accounts(mode);
            // The user picks the other account while the turn still runs on the first.
            shell.choose(Menu::Provider, "work", &mut actions);
            actions.clear();
            run_out(&mut shell, &session, unix_now() + 3_600, &mut actions);
            let send = actions.iter().any(|a| matches!(a, Action::Send { session, .. } if session.account == "work"));
            assert!(send, "{mode:?}: it goes on with the account chosen, at once");
            let thread = &shell.threads[&session];
            assert!(thread.busy && thread.resume.is_none(), "{mode:?}");
            assert!(thread.session.entries.iter().any(
                |entry| matches!(entry, Entry::Note { text } if text == "Claude is out of usage · going on with Work")
            ));
        }

        // With the chosen account out too, it waits for that one.
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Wait);
        shell.choose(Menu::Provider, "work", &mut actions);
        let later = unix_now() + 7_200;
        shell.limits.insert("work".into(), spent(later));
        actions.clear();
        run_out(&mut shell, &session, unix_now() + 3_600, &mut actions);
        assert!(sent(&actions).is_empty());
        assert_eq!(shell.threads[&session].resume.as_ref().map(|resume| resume.at), Some(later + GRACE));
    }

    #[test]
    fn another_account_takes_over_with_the_same_model() {
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Switch);
        run_out(&mut shell, &session, unix_now() + 3_600, &mut actions);
        let agent = shell.agent_in_use().expect("agent");
        assert_eq!((agent.connection.as_str(), agent.model.as_str(), agent.effort.as_str()), ("work", "opus", "high"));
        // The new account gets the gist of the conversation in a process of its own, and is told to go on.
        let closed = actions.iter().position(|a| matches!(a, Action::CloseLive(closed) if *closed == session));
        let send = actions.iter().position(|a| matches!(a, Action::Send { session, .. } if session.account == "work"));
        assert!(matches!((closed, send), (Some(closed), Some(send)) if closed < send));
        assert!(matches!(&sent(&actions)[..], [text] if text.contains("User: Fix the bug") && text.ends_with(GO_ON)));
        let thread = &shell.threads[&session];
        assert!(thread.session.entries.iter().any(
            |entry| matches!(entry, Entry::Note { text } if text == "Claude is out of usage · going on with Work")
        ));
        // The agent's next sessions start where there is usage too.
        assert_eq!(shell.selected_agent().map(|agent| agent.connection.as_str()), Some("work"));
    }

    #[test]
    fn a_full_week_of_another_model_leaves_the_account_to_this_one() {
        // Work ran into Fable's own week, days from now; its 5-hour and weekly limits have room.
        let fable_refused = || {
            let lifts = unix_now() + 3 * 86_400;
            let windows = vec![
                window("five_hour", 0.2, unix_now() + 3_600),
                window("seven_day", 0.4, lifts),
                window("seven_day_overage_included", 1.0, lifts),
            ];
            let kind = "seven_day_overage_included".to_owned();
            Limits { at: unix_now(), status: "rejected".into(), resets: lifts, kind, windows }
        };
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Switch);
        shell.limits.insert("work".into(), fable_refused());
        let opus = shell.agent_of(&session).expect("agent");
        assert_eq!(shell.out_until("work", &opus), None, "Opus is not stopped by Fable's week");
        // The session on Opus runs out of its own account's 5 hours: Work takes over.
        run_out(&mut shell, &session, unix_now() + 3_600, &mut actions);
        assert_eq!(shell.agent_of(&session).map(|agent| agent.connection).as_deref(), Some("work"));

        // On Fable it is: that session waits for its own account instead.
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Switch);
        shell.limits.insert("work".into(), fable_refused());
        let mut fable = shell.agent_of(&session).expect("agent");
        fable.model = "claude-fable-5-2".into();
        shell.threads.get_mut(&session).unwrap().session.keep_choice(&fable);
        assert!(shell.out_until("work", &fable).is_some());
        run_out(&mut shell, &session, unix_now() + 3_600, &mut actions);
        assert_eq!(shell.agent_of(&session).map(|agent| agent.connection).as_deref(), Some(Connection::CLAUDE_AGENT));
        assert!(shell.threads[&session].resume.is_some(), "it waits");
    }

    #[test]
    fn a_window_stops_the_models_it_counts() {
        let now = 1_000;
        let named = |name: &str, label: &str| LimitWindow { label: label.into(), ..window(name, 1.0, now + 500) };
        let family = |name: &str, label: &str| window_models(&named(name, label)).into_iter().next();
        assert_eq!(family("five_hour", ""), None);
        assert_eq!(family("seven_day", ""), None);
        assert_eq!(family("seven_day_oauth_apps", ""), None);
        assert_eq!(family("seven_day_opus", "").as_deref(), Some("opus"));
        assert_eq!(family("seven_day_overage_included", "").as_deref(), Some("fable"));
        assert_eq!(family("seven_day_overage_included", "Fable 2").as_deref(), Some("fable"));
        assert_eq!(family("seven_day_fable_2", "").as_deref(), Some("fable"));
        assert_eq!(family("monthly_cap", "Credits"), None, "a cap with a label is the whole plan's");

        // Antigravity's groups of models: a full one leaves the other's models going.
        let (gemini, others) =
            (named("five_hour_gemini", "Gemini"), named("five_hour_claude_and_gpt", "Claude and GPT"));
        let stopped = |window: &LimitWindow| ["gemini-4-neon", "claude-opus-5-5", "gpt-6"].map(|m| stops(window, m));
        assert_eq!((stopped(&gemini), stopped(&others)), ([true, false, false], [false, true, true]));

        let refused = |kind: &str, windows: Vec<LimitWindow>| Limits {
            at: now,
            status: "rejected".into(),
            resets: now + 500,
            kind: kind.into(),
            windows,
        };
        let fable_week = refused("seven_day_overage_included", vec![named("seven_day_overage_included", "")]);
        assert_eq!(out_for(&fable_week, "claude-opus-5-5", now), None);
        assert_eq!(out_for(&fable_week, "claude-fable-5-2", now), Some(now + 500));
        assert_eq!(out_for(&fable_week, "", now), Some(now + 500), "a model not known yet counts as stopped");
        // The 5 hours stop every model; refused by them, a full week of Opus's own adds its time for Opus only.
        let mut both = refused("five_hour", vec![named("five_hour", "")]);
        both.windows.push(LimitWindow { resets: now + 9_000, ..named("seven_day_opus", "") });
        assert_eq!(out_for(&both, "claude-fable-5-2", now), Some(now + 500));
        assert_eq!(out_for(&both, "claude-opus-5-5", now), Some(now + 9_000));
        // Not refused, nothing is out, whatever is full.
        assert_eq!(out_for(&Limits { status: "allowed".into(), ..both }, "claude-opus-5-5", now), None);
    }

    #[test]
    fn only_the_session_that_ran_out_moves() {
        let (mut shell, first, mut actions) = two_accounts(OutOfLimits::Switch);
        shell.agent_event(&first, AgentEvent::TurnEnded { problem: None }, &mut actions);
        // A second session of the agent, on the same account, is the one that runs out.
        shell.new_session();
        shell.send("Something else", false, Vec::new(), &mut actions);
        let second = shell.current.clone().expect("a session");
        shell.agent_event(&second, AgentEvent::Remote("r2".into()), &mut actions);
        run_out(&mut shell, &second, unix_now() + 3_600, &mut actions);
        assert_eq!(shell.agent_of(&second).map(|agent| agent.connection).as_deref(), Some("work"));
        // The first was not stopped by anything: it is where it was left, with its conversation.
        let kept = shell.agent_of(&first).expect("agent");
        assert_eq!((kept.connection.as_str(), kept.model.as_str()), (Connection::CLAUDE_AGENT, "opus"));
        let thread = &shell.threads[&first];
        assert_eq!((thread.session.account.as_str(), thread.session.remote.as_str()), (Connection::CLAUDE_AGENT, "r1"));
    }

    #[test]
    fn with_every_account_out_it_waits_for_the_first_to_lift() {
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Switch);
        let soon = unix_now() + 900;
        shell.limits.insert("work".into(), spent(soon));
        run_out(&mut shell, &session, unix_now() + 7_200, &mut actions);
        assert!(sent(&actions).is_empty());
        let resume = shell.threads[&session].resume.clone().expect("it waits");
        assert_eq!((resume.at, resume.all_out), (soon + GRACE, true), "for the account that lifts first");
        // That one lifts first, and takes over.
        lift(&mut shell, &session, "work");
        shell.tick(&mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::Send { session, .. } if session.account == "work")));
        assert_eq!(shell.agent_in_use().map(|agent| agent.connection).as_deref(), Some("work"));
    }

    /// One Claude account and a session at work on it, when the settings say to go on with another
    /// account. `known` is whether the app was told who is signed in to it.
    fn one_account(known: bool) -> (Shell, String, Vec<Action>) {
        let config = Config { out_of_limits: Some(OutOfLimits::Switch.key().to_owned()), ..Config::default() };
        let mut shell = Shell::new(config, vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        if known {
            let mut info = ClaudeInfo::default();
            info.account.email = "me@example.com".into();
            shell.claude_info(Connection::CLAUDE_AGENT, Ok(info));
        }
        shell.send("Fix the bug", false, Vec::new(), &mut actions);
        let session = shell.current.clone().expect("a session");
        shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
        actions.clear();
        (shell, session, actions)
    }

    #[test]
    fn with_no_other_account_it_waits_for_its_own_and_goes_on() {
        for known in [true, false] {
            let (mut shell, session, mut actions) = one_account(known);
            let resets = unix_now() + 3_600;
            run_out(&mut shell, &session, resets, &mut actions);
            assert!(sent(&actions).is_empty(), "known {known}: nothing goes while the account is out");
            let resume = shell.threads[&session].resume.clone().expect("it waits");
            assert_eq!(resume.at, resets + GRACE, "known {known}: until its own limit lifts");
            assert!(!resume.all_out, "known {known}: there is no other account to say that of");
            assert_eq!(shell.next_wake(), Some(resets + GRACE), "known {known}");
            lift(&mut shell, &session, Connection::CLAUDE_AGENT);
            shell.tick(&mut actions);
            assert_eq!(sent(&actions), [GO_ON], "known {known}: it goes on where it was");
            let thread = &shell.threads[&session];
            assert!(thread.busy && thread.resume.is_none(), "known {known}");
            assert_eq!(
                shell.agent_of(&session).map(|agent| agent.connection).as_deref(),
                Some(Connection::CLAUDE_AGENT)
            );
        }
    }

    #[test]
    fn stop_stops_and_a_session_that_keeps_running_out_gives_up() {
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Stop);
        run_out(&mut shell, &session, unix_now() + 600, &mut actions);
        assert!(shell.threads[&session].resume.is_none() && sent(&actions).is_empty());

        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Wait);
        if let Some(thread) = shell.threads.get_mut(&session) {
            thread.tries = TRIES;
        }
        run_out(&mut shell, &session, unix_now() + 600, &mut actions);
        assert!(shell.threads[&session].resume.is_none());
        assert!(shell.notices.iter().any(|notice| notice.contains("no longer goes on by itself")));
        // A turn that ends well starts the count over.
        shell.send("Try again", false, Vec::new(), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert_eq!(shell.threads[&session].tries, 0);
    }

    #[test]
    fn an_antigravity_or_grok_session_never_goes_on_or_changes_accounts_by_itself() {
        let kinds = [Connection::antigravity("Antigravity"), Connection::grok("Grok Build")];
        for (mode, first) in OutOfLimits::ALL.into_iter().flat_map(|mode| kinds.clone().map(|kind| (mode, kind))) {
            // Two accounts, the second with usage left.
            let second = Connection { id: "agy-work".into(), name: "Work".into(), ..first.clone() };
            let mut config = Config::default();
            config.connections.extend([first.clone(), second.clone()]);
            config.out_of_limits = Some(mode.key().to_owned());
            let agent = Agent { connection: first.id.clone(), ..Agent::new("Scout") };
            let mut shell = Shell::new(config, vec![agent], Vec::new());
            let mut actions = Vec::new();
            shell.start(&mut actions);
            for account in [&first, &second] {
                let offer = atroxabot_core::AcpInfo { signed_in: true, ..Default::default() };
                shell.acp_info(&account.id, Ok(offer));
            }
            shell.send("Fix the bug", false, Vec::new(), &mut actions);
            let session = shell.current.clone().expect("a session");
            shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
            actions.clear();
            // It only refuses the turn, without saying until when.
            shell.agent_event(&session, AgentEvent::LimitReached, &mut actions);
            shell.agent_event(&session, AgentEvent::TurnEnded { problem: Some("refused".into()) }, &mut actions);
            let thread = &shell.threads[&session];
            assert!(sent(&actions).is_empty() && thread.resume.is_none(), "{mode:?}: it stops there");
            assert_eq!(shell.agent_of(&session).map(|agent| agent.connection), Some(first.id.clone()), "{mode:?}");
            assert_eq!(shell.next_wake(), None, "{mode:?}: nothing is tried again later");
            // The user sends it on, or moves it, by hand.
            shell.send("Go on", false, Vec::new(), &mut actions);
            assert_eq!(sent(&actions), ["Go on"], "{mode:?}");
        }
    }

    #[test]
    fn a_turn_that_was_refused_but_went_on_is_not_stopped() {
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Wait);
        // Refused for the plan, carried on extra usage: the turn ends well.
        let limits = Limits {
            at: unix_now(),
            status: "rejected".into(),
            resets: unix_now() + 600,
            kind: String::new(),
            windows: Vec::new(),
        };
        shell.agent_event(&session, AgentEvent::Limits(limits), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(shell.threads[&session].resume.is_none());
        // Stopped by the user while refused: that is what they asked for.
        shell.send("Go on", false, Vec::new(), &mut actions);
        shell.agent_event(&session, AgentEvent::LimitReached, &mut actions);
        if let Some(thread) = shell.threads.get_mut(&session) {
            thread.stopping = true;
        }
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: Some("x".into()) }, &mut actions);
        assert!(shell.threads[&session].resume.is_none());
    }

    #[test]
    fn a_limit_without_a_time_is_tried_again_later() {
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Wait);
        shell.agent_event(&session, AgentEvent::LimitReached, &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: Some("Rejected (429)".into()) }, &mut actions);
        let at = shell.threads[&session].resume.as_ref().map(|resume| resume.at).expect("it waits");
        assert!(at > unix_now() + RETRY - 5 && at <= unix_now() + RETRY);
        assert_eq!(
            shell.out_until(Connection::CLAUDE_AGENT, &shell.agent_of(&session).unwrap()),
            Some(0),
            "the account counts as out meanwhile"
        );

        // A refusal long since lifted does not make the account look fresh to the next one.
        let (mut shell, session, mut actions) = two_accounts(OutOfLimits::Switch);
        let stale = Limits { at: 1, status: "rejected".into(), resets: 2, kind: String::new(), windows: Vec::new() };
        shell.limits.insert("work".into(), stale.clone());
        shell.limits.insert(Connection::CLAUDE_AGENT.into(), stale);
        shell.agent_event(&session, AgentEvent::LimitReached, &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: Some("Rejected".into()) }, &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::Send { session, .. } if session.account == "work")));
        assert_eq!(shell.out_until(Connection::CLAUDE_AGENT, &shell.agent_of(&session).unwrap()), Some(0));
    }

    #[test]
    fn only_kin_providers_keep_the_model() {
        let mut config = Config::default();
        config.connections.push(Connection {
            id: "work".into(),
            config_dir: "/w".into(),
            ..Connection::claude_agent()
        });
        config.connections.push(Connection { id: "or".into(), kind: ConnectionKind::OpenAi, ..Connection::default() });
        let mut agent = Agent::new("Scout");
        (agent.model, agent.effort) = ("opus".into(), "high".into());
        let mut shell = Shell::new(config, vec![agent.clone()], Vec::new());
        assert!(shell.kin(Connection::CLAUDE_AGENT, "work") && shell.kin("or", "or"));
        assert!(!shell.kin(Connection::CLAUDE_AGENT, "or") && !shell.kin("work", "gone"));

        // The agent editor moves it to another Claude account: the model and effort stay.
        let mut actions = Vec::new();
        let edited = Agent { connection: "work".into(), model: String::new(), effort: String::new(), ..agent };
        shell.save_agent(edited, &mut actions);
        let agent = shell.selected_agent().cloned().expect("agent");
        assert_eq!((agent.connection.as_str(), agent.model.as_str(), agent.effort.as_str()), ("work", "opus", "high"));
        // To another kind of provider the model means nothing; how hard it thinks still does.
        shell.choose(Menu::Provider, "or", &mut actions);
        let agent = shell.selected_agent().cloned().expect("agent");
        assert_eq!((agent.connection.as_str(), agent.model.as_str(), agent.effort.as_str()), ("or", "", "high"));
    }
}
