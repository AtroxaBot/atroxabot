//! The app's one screen: agents and their sessions in the sidebar, the open
//! session on the canvas beside it, the side panel (usage and git) right of
//! that, and the agent editor, the settings, the statistics, the spotlight,
//! a file's diff, a picture and a diagram opened whole as modals over all of it.
//!
//! The shell owns what the user sees and edits (the config, the agents, the
//! open sessions) and asks the app for everything that needs a thread, a
//! file or a device through [`Action`]s. What comes back (engine events,
//! loaded sessions, model lists, call events) is applied here.

mod agent_form;
mod balance;
mod call;
mod change;
mod chart;
mod composer;
mod find;
mod group;
mod history;
mod lead;
mod lead_apart;
mod lead_models;
mod lead_page;
#[cfg(test)]
mod lead_scenes;
mod limits;
mod menu;
#[cfg(test)]
mod motion_scenes;
mod panel;
#[cfg(test)]
mod perf;
mod picture;
mod place;
#[cfg(test)]
mod place_scenes;
mod plan;
mod providers;
mod question;
mod queue;
mod settings;
mod sidebar;
mod skills;
#[cfg(test)]
pub(crate) mod snapshot;
mod speech;
mod spotlight;
mod stats;
mod steps;
mod thread;
mod tools;
mod update;
mod voice;
mod warm;
mod widgets;
mod worktrees;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use arboard::Clipboard;
use atroxabot_core::lead::What;
use atroxabot_core::notes;
use atroxabot_core::stats::{Ledger, Record};
use atroxabot_core::{
    AcpError, AcpInfo, Agent, AgentEvent, CALL_ENDED, CALL_STARTED, ClaudeError, ClaudeInfo, ClaudeMcpServer,
    CodexError, CodexInfo, Config, Connection, ConnectionKind, Error, KnownModels, Lead, LimitWindow, Limits, Model,
    Notifications, SearchHit, Sender, Session, SessionSummary, Verdict, unix_now,
};
use atroxabot_voice::CallEvent;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
use winit::window::CursorIcon;

use self::agent_form::AgentForm;
use self::call::CallView;
use self::composer::Composer;
use self::menu::{Menu, MenuState, folder_name};
use self::panel::{DiffView, GitView};
use self::question::QuestionForm;
use self::settings::{Settings, Tab};
use self::skills::SkillsView;
use self::spotlight::{Spotlight, Target};
use self::stats::StatsView;
use self::thread::{Around, Cut, Queued, Thread};
use self::update::Updater;
use self::widgets::{Scroll, line_field, veiled};
use crate::app::Action;
use crate::editor::Editor;
use crate::notice::{Kind, Notice};
use crate::orb::{self, Mood};
use crate::paint::{Color, Painter, Rect, fade, mix};
use crate::theme::{self, Scheme};
use crate::ui::{ButtonStyle, Ui, button, edit_key, icon, icon_button, id};

/// The model a Claude API connection uses when an agent names none.
const DEFAULT_CLAUDE: &str = "claude-opus-5-5";
/// Most of an earlier conversation handed to a Claude account that takes it over, in bytes.
const TAKEOVER_BUDGET: usize = 24_000;
/// How long a turn gets to stop when asked, before Stop pressed again ends it in the app: longer than any
/// engine takes to stop, and than a second press that was not meant.
const STOP_PATIENCE: Duration = Duration::from_secs(3);
/// How full a window of an account's plan may be for the app to still ask it for a guess at the next
/// message: what is left after that is for the work.
const GUESS_UNTIL: f64 = 0.9;

/// What is open over the screen.
enum Modal {
    /// An agent being created or edited.
    Agent(Box<AgentForm>),
    /// The settings.
    Settings(Box<Settings>),
    /// The search over sessions, agents and things to do.
    Spotlight(Box<Spotlight>),
    /// The usage statistics.
    Stats(Box<StatsView>),
    /// A changed file's diff.
    Diff(Box<DiffView>),
    /// A picture of the conversation, whole: the file it is.
    Picture(Box<picture::Look>),
    /// A diagram of the conversation, large.
    Diagram(Box<chart::Chart>),
}

/// The models an API connection offers, as far as the app knows.
#[derive(Debug, Clone, Default)]
enum Models {
    /// Being fetched.
    #[default]
    Loading,
    /// What the provider listed.
    Ready(Vec<Model>),
    /// Why they could not be listed.
    Failed(String),
}

/// The MCP servers Claude Code gives a Claude account's sessions (its
/// claude.ai connectors among them), as far as it was asked.
#[derive(Debug, Clone)]
pub(super) enum Connectors {
    /// Being asked.
    Loading,
    /// The servers and how each is doing.
    Ready(Vec<ClaudeMcpServer>),
    /// Why Claude Code could not say.
    Failed(String),
}

/// A command-line agent the app runs as installed: Claude Code, Codex, Antigravity or Grok Build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cli {
    /// Claude Code, for Claude accounts.
    Claude,
    /// The Codex CLI, for Codex accounts.
    Codex,
    /// The Antigravity CLI (`agy`), for Antigravity accounts.
    Antigravity,
    /// The Grok Build CLI (`grok`), for Grok accounts.
    Grok,
}

/// What an account says while its tool's installer is open and the tool is not found yet.
const INSTALLING: &str = "Installing: finish in the installer's window";

/// What is known of an account: what its tool said when asked.
#[derive(Debug, Clone)]
enum Known<T> {
    /// Being asked, or not asked yet.
    Checking,
    /// Its tool is not installed.
    Missing,
    /// It could not be asked; why.
    Failed(String),
    /// Its models and who is signed in.
    Ready(Box<T>),
}

/// What Claude Code said of a Claude account.
type Account = Known<ClaudeInfo>;
/// What Codex said of a Codex account.
type CodexAccount = Known<CodexInfo>;
/// What Antigravity or Grok Build said of one of its accounts.
type AcpAccount = Known<AcpInfo>;

/// How an account of Codex, Antigravity or Grok Build stands, for its row in the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standing {
    /// Signed in.
    SignedIn,
    /// Its tool answered, and no one is signed in.
    SignedOut,
    /// Its tool is not installed.
    Missing,
    /// Not known yet.
    Unknown,
}

/// How far up the page the message box of a session not begun yet stands, as a part of the page's height.
const START_UP: f32 = 0.42;
/// Most sessions to go on with under it, and how tall the row of one is.
const RECENT: usize = 4;
const RECENT_H: f32 = 42.0;
/// How much of what a session will be told its page shows before it begins, in characters.
const BRIEF_SHOWN: usize = 320;

/// A message on its way into a session: the user's, or what comes in their place.
#[derive(Default)]
struct Outgoing<'a> {
    /// Its words.
    text: &'a str,
    /// The files that go with it.
    files: &'a [String],
    /// Who it is from.
    by: Sender,
    /// What the agent is told before it.
    note: &'a str,
    /// The user said it on a call.
    spoken: bool,
    /// The agent was stopped for it.
    interrupted: bool,
}

/// What a session thinks with: its provider, model and effort, as it keeps them.
type Thinks = (String, String, String);

/// The whole user interface.
pub struct Shell {
    /// The user's settings; the app saves them when asked to.
    pub config: Config,
    agents: Vec<Agent>,
    /// Every saved session, in the order the sidebar lists them: the
    /// user's own, a new one on top.
    sessions: Vec<SessionSummary>,
    /// The sessions the app works with, by id: opened, or at work. Long left alone, one goes (`warm.rs`).
    threads: HashMap<String, Thread>,
    /// The selected agent.
    agent: Option<String>,
    /// The open session, one of the selected agent's.
    current: Option<String>,
    /// The session that was open when the clock was last looked at: one
    /// that is no longer has just been left (`warm.rs`).
    looked: Option<String>,
    modal: Option<Modal>,
    /// The modal that shows was opened by the press of the mouse that is down, or was down last (the
    /// microphone is held to speak, so it acts when it is pressed): letting go of that press is no click
    /// beside it.
    modal_by_press: bool,
    /// The side panel floats over the session (the window has no room to
    /// set it beside it): Esc and a click outside it close it.
    panel_floats: bool,
    composer: Composer,
    menu: Option<MenuState>,
    /// How large the window was when it was last drawn: an open list does not outlive another size
    /// ([`Shell::menu_goes_with_its_button`]).
    laid_out: Option<(f32, f32)>,
    /// Model lists of API connections, by connection id.
    models: HashMap<String, Models>,
    /// What Claude Code says of each Claude account, by connection id.
    claude: HashMap<String, Account>,
    /// What Codex says of each Codex account, by connection id.
    codex: HashMap<String, CodexAccount>,
    /// What Antigravity or Grok Build says of each of its accounts, by connection id.
    acp: HashMap<String, AcpAccount>,
    /// The Antigravity and Grok accounts being asked about now: starting Antigravity takes a while, so none is
    /// asked twice at once.
    acp_asked: HashSet<String>,
    /// The tools whose installer was opened and that have not been found since.
    installing: HashSet<Cli>,
    /// Whether each tool was on disk when last looked for (`tools.rs`): what says so without an account.
    found: HashMap<Cli, bool>,
    /// The tools whose updater was opened: their accounts are asked again when the user comes back.
    updated: HashSet<Cli>,
    /// Problems to tell the user about, each on a card under the top bar until they dismiss it; oldest first.
    notices: Vec<String>,
    /// Warnings from the agents' processes already told this run: each process says them again as it starts.
    warned: HashSet<String>,
    call: Option<CallView>,
    sidebar_scroll: Scroll,
    /// How far the side panel is scrolled, when it is taller than the window.
    panel_scroll: Scroll,
    /// The repository of the folder the open session works in, for the side panel.
    git: GitView,
    /// The open session's title while it is being changed in the top bar.
    renaming: Option<Editor>,
    /// The user's own pictures of providers, by the name each is filed under.
    icons: HashMap<String, String>,
    /// Where each account's plan limits stand, as last reported, by connection id.
    limits: HashMap<String, Limits>,
    /// The models each account offered the last time it said so, by connection id: what a session's
    /// model is called until its account answers.
    known_models: KnownModels,
    /// How asking each account where its plan limits stand goes, by connection id (`plan.rs`).
    checks: HashMap<String, plan::Check>,
    /// The Antigravity account whose limits the side panel shows, once they were asked about for that.
    limits_shown: Option<String>,
    /// What each API provider that tells said its account has left, by connection id (`balance.rs`).
    balances: HashMap<String, balance::Standing>,
    /// The time a test's scene is drawn at, where what it shows goes by the hour of the week (a
    /// balance's peak price): `None` is the clock's.
    #[cfg(test)]
    clock: Option<u64>,
    /// The answers being given to the question the agent asks.
    question: Option<QuestionForm>,
    /// A session whose delete button was clicked once: again deletes it.
    confirm_delete: Option<String>,
    /// Some saved sessions could not be read and are not listed: which session is the last of its
    /// project is not known, so no project's notes go with a session.
    pub unlisted: bool,
    /// How many cores this computer has for agents to run on; none where the system cannot hold them to some.
    pub cores: usize,
    /// The sessions looked at, for going back and forward through them (`history.rs`).
    history: history::History,
    /// The last message was spoken, so the next typed one says the call ended.
    was_on_call: bool,
    /// The folder the next new session will work in.
    pending_folder: String,
    /// Whether it will work there in a git worktree of its own.
    pending_worktree: bool,
    /// The names of what sessions think with, and when each was looked up:
    /// for the rows that name them (`Shell::runs_on`).
    model_names: RefCell<HashMap<Thinks, (Instant, String)>>,
    /// With no session open: the page is that of the selected agent's lead, which has none yet (`lead.rs`).
    leading: bool,
    /// The leads the user wrote to since the app was started.
    leads_met: HashSet<String>,
    /// The files each session changed since then, by session.
    changes: HashMap<String, lead_apart::Changes>,
    /// How each session's worktree stood when it was last looked at, by session.
    worktrees: HashMap<String, atroxabot_core::worktree::State>,
    /// Worktree folders left without a session that were kept (they hold changes).
    orphans: Vec<atroxabot_core::worktree::Orphan>,
    /// How much disk each worktree's folder takes, once the settings asked.
    sizes: HashMap<String, u64>,
    /// The worktrees are being looked at, and when that was last asked for.
    sweeping: bool,
    swept: Option<Instant>,
    /// The agent or session the mouse holds in the sidebar.
    drag: Option<sidebar::Drag>,
    /// The row that was let go, until it lies in its place.
    landing: Option<sidebar::Held>,
    /// The other agent a carried session is over, which takes it where it is let go.
    over: Option<sidebar::Over>,
    /// The agents that opened for a session held over them, by id, until it lies in its place.
    peeked: Vec<String>,
    /// How tall the message box was that a session begins with, with the room around it.
    start_box: f32,
    /// The skill library, and the repositories looked in.
    skills: SkillsView,
    /// How far updating the app has come: only ever as far as the user clicked.
    updater: Updater,
    /// Each Claude account's MCP servers and connectors, by connection id,
    /// once the MCP settings asked for them.
    connectors: HashMap<String, Connectors>,
    /// The message being sent goes on after a usage limit stopped its session (`limits.rs`).
    going_on: bool,
    /// What the app knows of speaking to it, and what is being said (`speech.rs`).
    speech: speech::SpeechView,
}

impl Shell {
    /// The interface over the saved `config`, `agents` and `sessions`
    /// (newest first, as the store lists them).
    pub fn new(config: Config, mut agents: Vec<Agent>, mut sessions: Vec<SessionSummary>) -> Self {
        agents.sort_by_key(|a| a.created);
        // The order the user dragged them into; one made since comes after them.
        let places: HashMap<&str, usize> = config.agent_order.iter().map(String::as_str).zip(0..).collect();
        agents.sort_by_key(|agent| places.get(agent.id.as_str()).copied().unwrap_or(usize::MAX));
        // The order the user dragged them into; one started since stays before them, newest first.
        let places: HashMap<&str, usize> = config.session_order.iter().map(String::as_str).zip(1..).collect();
        sessions.sort_by_key(|session| places.get(session.id.as_str()).copied().unwrap_or(0));
        let agent = config.last_agent.clone().filter(|id| agents.iter().any(|a| a.id == *id));
        let agent = agent.or_else(|| agents.first().map(|a| a.id.clone()));
        // With nobody to talk to yet, the first thing to do is make someone.
        let modal = agents.is_empty().then(|| Modal::Agent(Box::new(AgentForm::new(None))));
        Self {
            config,
            agents,
            sessions,
            threads: HashMap::new(),
            agent,
            current: None,
            looked: None,
            modal,
            modal_by_press: false,
            panel_floats: false,
            laid_out: None,
            composer: Composer::default(),
            menu: None,
            models: HashMap::new(),
            claude: HashMap::new(),
            codex: HashMap::new(),
            acp: HashMap::new(),
            acp_asked: HashSet::new(),
            installing: HashSet::new(),
            found: HashMap::new(),
            updated: HashSet::new(),
            notices: Vec::new(),
            warned: HashSet::new(),
            call: None,
            history: history::History::default(),
            unlisted: false,
            cores: 0,
            sidebar_scroll: Scroll::default(),
            panel_scroll: Scroll::default(),
            git: GitView::default(),
            renaming: None,
            icons: HashMap::new(),
            limits: HashMap::new(),
            known_models: KnownModels::new(),
            checks: HashMap::new(),
            limits_shown: None,
            balances: HashMap::new(),
            #[cfg(test)]
            clock: None,
            question: None,
            confirm_delete: None,
            was_on_call: false,
            pending_folder: String::new(),
            pending_worktree: false,
            model_names: RefCell::default(),
            leading: false,
            leads_met: HashSet::new(),
            changes: HashMap::new(),
            worktrees: HashMap::new(),
            orphans: Vec::new(),
            sizes: HashMap::new(),
            sweeping: false,
            swept: None,
            drag: None,
            landing: None,
            over: None,
            peeked: Vec::new(),
            start_box: 0.0,
            skills: SkillsView::default(),
            updater: Updater::default(),
            connectors: HashMap::new(),
            going_on: false,
            speech: speech::SpeechView::default(),
        }
    }

    /// Opens the selected agent's latest session and asks the tool of every
    /// account what the account offers; call once after `new`.
    pub fn start(&mut self, actions: &mut Vec<Action>) {
        self.skills.start(atroxabot_core::skills::Job::Load, actions);
        // Which of the accounts' tools are installed, for the ones no account speaks for.
        actions.push(Action::FindTools);
        for connection in self.config.all_connections() {
            self.probe(&connection, actions);
        }
        if let Some(agent) = self.agent.clone() {
            self.select_agent(&agent, actions);
        }
        // What was merged or left behind since the last run is cleaned up.
        self.sweep_worktrees(actions);
        self.look_at_speech(actions);
    }

    /// What a skill library job came to.
    pub fn skills_report(&mut self, report: atroxabot_core::skills::Report) {
        if let Some(problem) = self.skills.report(report) {
            self.notify(problem);
        }
    }

    /// The user's own pictures of providers: image files in the `icons`
    /// folder, by name (`claude`, `anthropic`, `openrouter`, …).
    pub fn set_icons(&mut self, icons: HashMap<String, String>) {
        self.icons = icons;
    }

    /// The accounts' plan limits as they were last reported, kept from earlier runs.
    pub fn set_limits(&mut self, limits: HashMap<String, Limits>) {
        self.limits = limits;
    }

    /// The models the accounts offered when the app last ran.
    pub fn set_models(&mut self, models: KnownModels) {
        self.known_models = models;
    }

    /// Asks Claude Code (or Codex, Antigravity, Grok Build) what the account `connection` offers.
    fn probe(&mut self, connection: &Connection, actions: &mut Vec<Action>) {
        match connection.kind {
            ConnectionKind::ClaudeAgent => {
                self.claude.entry(connection.id.clone()).or_insert(Account::Checking);
                actions.push(Action::ProbeClaude(Box::new(connection.clone())));
            }
            ConnectionKind::Codex => {
                self.codex.entry(connection.id.clone()).or_insert(CodexAccount::Checking);
                actions.push(Action::ProbeCodex(Box::new(connection.clone())));
            }
            // What is kept of it, where anything is: starting Antigravity to ask takes a while. (Grok
            // answers at once, and is always asked.)
            ConnectionKind::Antigravity | ConnectionKind::Grok => {
                self.acp.entry(connection.id.clone()).or_insert(AcpAccount::Checking);
                self.ask_acp(connection, false, actions);
            }
            ConnectionKind::ClaudeApi | ConnectionKind::OpenAi => {}
        }
    }

    /// Asks Antigravity or Grok Build what the account `connection` offers, unless it is being asked
    /// already: what is kept of it, or (`fresh`) by starting Antigravity, which takes it a while.
    fn ask_acp(&mut self, connection: &Connection, fresh: bool, actions: &mut Vec<Action>) {
        if self.acp_asked.insert(connection.id.clone()) {
            actions.push(Action::ProbeAcp { connection: Box::new(connection.clone()), fresh });
        }
    }

    /// Antigravity or Grok Build answered (or could not) about its account `connection`.
    pub fn acp_info(&mut self, connection: &str, result: Result<AcpInfo, AcpError>) {
        self.acp_asked.remove(connection);
        let account = match result {
            Ok(info) => {
                if let Some(cli) = self.config.connection(connection).and_then(|account| Cli::of(account.kind)) {
                    self.installing.remove(&cli);
                }
                AcpAccount::Ready(Box::new(info))
            }
            Err(AcpError::NotFound) => AcpAccount::Missing,
            Err(e) => AcpAccount::Failed(e.to_string()),
        };
        self.acp.insert(connection.to_owned(), account);
    }

    /// Whether the Antigravity or Grok Build account `connection` is known to be signed in.
    fn acp_signed_in(&self, connection: &str) -> bool {
        matches!(self.acp.get(connection), Some(AcpAccount::Ready(info)) if info.signed_in)
    }

    /// How the account `connection` (of Claude, Codex, Antigravity or Grok Build) stands.
    pub(super) fn standing(&self, connection: &Connection) -> Standing {
        let (answered, missing) = match connection.kind {
            // One that is signed out says so; one that could not be asked (it crashed, or took too
            // long) is not offered a sign-in for it.
            ConnectionKind::Antigravity | ConnectionKind::Grok => {
                let state = self.acp.get(&connection.id);
                let answered = matches!(state, Some(AcpAccount::Ready(_)));
                (answered, matches!(state, Some(AcpAccount::Missing)))
            }
            ConnectionKind::ClaudeAgent => {
                let state = self.claude.get(&connection.id);
                (matches!(state, Some(Account::Ready(_) | Account::Failed(_))), matches!(state, Some(Account::Missing)))
            }
            _ => {
                let state = self.codex.get(&connection.id);
                let answered = matches!(state, Some(CodexAccount::Ready(_) | CodexAccount::Failed(_)));
                (answered, matches!(state, Some(CodexAccount::Missing)))
            }
        };
        match (self.signed_in(connection), answered, missing) {
            (true, ..) => Standing::SignedIn,
            (_, true, _) => Standing::SignedOut,
            (_, _, true) => Standing::Missing,
            _ => Standing::Unknown,
        }
    }

    /// Asks the tool of the account `connection` about it anew, as "Check again" behind its dots does.
    pub(super) fn read_anew(&mut self, connection: &Connection, actions: &mut Vec<Action>) {
        match connection.kind {
            ConnectionKind::Antigravity | ConnectionKind::Grok => {
                self.acp.insert(connection.id.clone(), AcpAccount::Checking);
                self.ask_acp(connection, true, actions);
            }
            ConnectionKind::Codex => {
                self.codex.insert(connection.id.clone(), CodexAccount::Checking);
                actions.push(Action::ProbeCodex(Box::new(connection.clone())));
            }
            ConnectionKind::ClaudeAgent => {
                self.claude.insert(connection.id.clone(), Account::Checking);
                actions.push(Action::ProbeClaude(Box::new(connection.clone())));
            }
            ConnectionKind::ClaudeApi | ConnectionKind::OpenAi => {}
        }
    }

    /// The account `connection` was just added and its sign-in opened: it is asked about when the
    /// user comes back to the window ([`Shell::focused`]), which passes over a Claude or Codex account
    /// that is being asked already. One nothing is known of shows as being checked.
    pub(super) fn signing_in(&mut self, connection: &Connection) {
        if connection.kind.is_acp() {
            self.acp.insert(connection.id.clone(), AcpAccount::Checking);
        }
    }

    /// The account `connection` left the list.
    pub(super) fn forget_account(&mut self, connection: &str) {
        self.claude.remove(connection);
        self.codex.remove(connection);
        self.acp.remove(connection);
        self.acp_asked.remove(connection);
    }

    /// Codex answered (or could not) about the Codex account `connection`.
    /// Where its plan's limits stand comes with the answer.
    pub fn codex_info(&mut self, connection: &str, result: Result<CodexInfo, CodexError>, actions: &mut Vec<Action>) {
        self.codex_checked(connection, matches!(&result, Ok(info) if info.limits.is_some()));
        let account = match result {
            Ok(info) => {
                if let Some(limits) = &info.limits {
                    let limits = atroxabot_core::codex_limits(limits);
                    merge_limits(self.limits.entry(connection.to_owned()).or_default(), limits);
                    actions.push(Action::SaveLimits(self.limits.clone()));
                }
                self.installing.remove(&Cli::Codex);
                CodexAccount::Ready(Box::new(info))
            }
            Err(CodexError::NotFound) => CodexAccount::Missing,
            Err(e) => CodexAccount::Failed(e.to_string()),
        };
        self.codex.insert(connection.to_owned(), account);
    }

    /// Whether the Codex account `connection` is known to be signed in.
    fn codex_signed_in(&self, connection: &str) -> bool {
        matches!(self.codex.get(connection), Some(CodexAccount::Ready(info)) if info.account.is_some())
    }

    /// Claude Code answered (or could not) about the Claude account `connection`.
    pub fn claude_info(&mut self, connection: &str, result: Result<ClaudeInfo, ClaudeError>) {
        let account = match result {
            Ok(info) => {
                self.installing.remove(&Cli::Claude);
                Account::Ready(Box::new(info))
            }
            Err(ClaudeError::NotFound) => Account::Missing,
            Err(e) => Account::Failed(e.to_string()),
        };
        self.claude.insert(connection.to_owned(), account);
    }

    /// The installer of `cli` is open in a terminal: what waits for it says
    /// so until it is found, which the app looks for again when the user
    /// comes back to its window ([`Shell::focused`]).
    pub fn installing(&mut self, cli: Cli) {
        self.installing.insert(cli);
    }

    /// Whether the installer of `cli` was opened and `cli` is not found yet.
    fn is_installing(&self, cli: Cli) -> bool {
        self.installing.contains(&cli)
    }

    /// Claude Code said (or could not say) which MCP servers a Claude account's sessions get.
    pub fn connectors_loaded(&mut self, connection: &str, result: Result<Vec<ClaudeMcpServer>, ClaudeError>) {
        let connectors = match result {
            Ok(servers) => Connectors::Ready(servers),
            Err(ClaudeError::NotFound) => Connectors::Failed("Claude Code is not installed.".to_owned()),
            Err(e) => Connectors::Failed(e.to_string()),
        };
        self.connectors.insert(connection.to_owned(), connectors);
    }

    /// The window has the user's attention again: an account they may just
    /// have signed in to (in the terminal the app opened) is asked about anew.
    pub fn focused(&mut self, actions: &mut Vec<Action>) {
        self.has_the_keyboard();
        // The files may have changed while the user was elsewhere, and a session's work been merged.
        self.refresh_git(actions);
        self.sweep_worktrees_again(actions);
        // And the plan's limits: a limit may have been reset on claude.ai.
        self.check_shown_limits(actions);
        // Only while the settings are open: that is where signing in starts.
        if !matches!(self.modal, Some(Modal::Settings(_))) {
            return;
        }
        // A connector may have been added on claude.ai meanwhile: the MCP settings ask again.
        self.connectors.retain(|_, connectors| matches!(connectors, Connectors::Loading));
        // A tool may have been installed meanwhile, by the installer opened here or by hand.
        actions.push(Action::FindTools);
        // One whose updater was opened says its version anew, signed in or not.
        let updated = std::mem::take(&mut self.updated);
        for connection in self.config.all_connections() {
            let Some(cli) = Cli::of(connection.kind) else { continue };
            if self.signed_in(&connection) && !updated.contains(&cli) {
                continue;
            }
            match connection.kind {
                ConnectionKind::ClaudeAgent if !matches!(self.claude.get(&connection.id), Some(Account::Checking)) => {
                    actions.push(Action::ProbeClaude(Box::new(connection)));
                }
                ConnectionKind::Codex if !matches!(self.codex.get(&connection.id), Some(CodexAccount::Checking)) => {
                    actions.push(Action::ProbeCodex(Box::new(connection)));
                }
                // Found since its installer ran, signed in since, or updated: only asking it says.
                kind if kind.is_acp() => self.ask_acp(&connection, true, actions),
                _ => {}
            }
        }
    }

    /// Shows a problem until the user dismisses it. An account that ran
    /// out of usage is no such problem: the conversation it stopped says
    /// so, and the tray above its message box says when it goes on.
    pub fn notify(&mut self, text: String) {
        // Said again, it is the same card.
        self.notices.retain(|notice| *notice != text);
        self.notices.push(text);
        // Old ones make way: three are plenty to read.
        let extra = self.notices.len().saturating_sub(3);
        self.notices.drain(..extra);
    }

    /// Whether `session` is the one the window shows.
    pub fn shows(&self, session: &str) -> bool {
        self.current.as_deref() == Some(session)
    }

    /// Whether an agent works in any session (or subagents it sent do), or a call is on.
    pub fn is_busy(&self) -> bool {
        self.call.is_some() || self.threads.values().any(Thread::works)
    }

    fn selected_agent(&self) -> Option<&Agent> {
        self.agent.as_deref().and_then(|id| self.agents.iter().find(|a| a.id == id))
    }

    /// The selected agent as the open session thinks with it: through the
    /// provider, with the model and at the effort the session keeps. A
    /// session still being read shows what the sidebar knows of it.
    fn agent_in_use(&self) -> Option<Agent> {
        let mut agent = self.selected_agent()?.clone();
        if let Some(thread) = self.thread() {
            self.apply_choice(&thread.session, &mut agent);
        }
        Some(agent)
    }

    /// Whether the open session's messages are still being read: nothing
    /// of it is changed or saved until they are in, or it would be saved
    /// over them.
    fn loading(&self) -> bool {
        self.thread().is_some_and(|thread| !thread.loaded)
    }

    /// Makes the provider, model and effort of `agent` (as
    /// [`Shell::agent_in_use`] gave it) the open session's, and the agent's
    /// own for the sessions it starts next. Its other sessions keep theirs.
    fn choose_thinking(&mut self, agent: Agent, actions: &mut Vec<Action>) {
        if self.loading() {
            return;
        }
        // Another model or effort goes to the process that runs, asked with the next message
        // (`App::start_turn`): only another provider needs another process.
        let moved = self.agent_in_use().is_none_or(|was| was.connection != agent.connection);
        if let Some(thread) = self.thread_mut() {
            thread.session.keep_choice(&agent);
            actions.push(Action::SaveSession(Box::new(thread.session.clone())));
        }
        self.store_agent(agent, actions);
        if let Some(session) = self.current.clone() {
            if moved {
                self.close_idle(&session, actions);
            }
            self.touch_summary(&session);
        }
    }

    /// Has the message box show what was written for the open session, or
    /// for the selected agent's next one.
    fn show_draft(&mut self) {
        if let Some(owner) = self.draft_owner() {
            self.composer.show(&owner);
        }
    }

    /// Whose message the message box holds: the open session's, or the selected agent's next one.
    fn draft_owner(&self) -> Option<String> {
        match (&self.current, &self.agent) {
            (Some(session), _) => Some(session.clone()),
            (None, Some(agent)) if self.leading => Some(composer::lead_of(agent)),
            (None, Some(agent)) => Some(composer::next_of(agent)),
            (None, None) => None,
        }
    }

    /// A quick model of `connection`, for a small job nobody chose a model for: what an account calls its
    /// quickest, or one of the provider's that is named like one. Empty when none is known.
    fn quick_model(&self, connection: &Connection) -> String {
        /// What makers call their quick models.
        const QUICK: [&str; 6] = ["haiku", "flash-lite", "nano", "mini", "flash", "small"];
        if connection.kind == ConnectionKind::ClaudeAgent {
            return "haiku".to_owned();
        }
        let Some(Models::Ready(models)) = self.models.get(&connection.id) else { return String::new() };
        // Whole parts of a name: there is a "mini" in every "gemini".
        let is_called = |id: &str, word: &str| {
            let parts =
                |name: &str| name.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase).collect::<Vec<_>>();
            parts(id).windows(parts(word).len()).any(|run| run == parts(word))
        };
        let named = |word: &&str| models.iter().find(|model| is_called(&model.id, word));
        QUICK.iter().find_map(named).or(models.first()).map(|model| model.id.clone()).unwrap_or_default()
    }

    /// What the model that tidies what was said is called.
    fn tidy_model_label(&self, connection: &Connection) -> String {
        let chosen = &self.config.speech.tidy_model;
        let model = if chosen.is_empty() { self.quick_model(connection) } else { chosen.clone() };
        if model.is_empty() {
            return "Choose a model".to_owned();
        }
        self.model_choices(connection).into_iter().find(|choice| choice.value == model).map_or(model, |c| c.label)
    }

    fn thread(&self) -> Option<&Thread> {
        self.current.as_deref().and_then(|id| self.threads.get(id))
    }

    fn thread_mut(&mut self) -> Option<&mut Thread> {
        self.current.as_deref().and_then(|id| self.threads.get_mut(id))
    }

    /// The connection `agent` thinks through, if it still exists.
    fn connection(&self, agent: &Agent) -> Option<Connection> {
        self.config.connection(&agent.connection)
    }

    /// The folder the open session works in, or the next one will.
    fn folder_in_use(&self) -> String {
        self.thread().map_or_else(|| self.pending_folder.clone(), |thread| thread.session.workdir.clone())
    }

    /// Makes `folder` the open session's (or the next one's) and remembers it.
    fn set_folder(&mut self, folder: &str, actions: &mut Vec<Action>) {
        if self.on_lead() {
            // Its sessions each have one; it has none.
            return;
        }
        if self.thread().is_some_and(|thread| thread.busy) {
            self.notify("Wait for the reply to finish, or stop it, before changing the folder.".into());
            return;
        }
        if self.worktree_in_use().is_some() {
            self.notify(
                "This session works in its own worktree. Start a new session to work in another folder.".into(),
            );
            return;
        }
        if self.loading() {
            return;
        }
        match self.thread_mut() {
            Some(thread) => {
                // Another project has notes of its own: what an account's session was told of the ones it
                // leaves is forgotten, and its next start says the new ones (its prompt names the folder, so
                // it changes anyway). An API session keeps the prompt it began with (`Session::system`).
                if notes::key(&thread.session.workdir) != notes::key(folder) {
                    thread.session.memory = None;
                }
                thread.session.project.clear();
                folder.clone_into(&mut thread.session.workdir);
                actions.push(Action::SaveSession(Box::new(thread.session.clone())));
            }
            None => folder.clone_into(&mut self.pending_folder),
        }
        // The sidebar knows which project it is in now.
        if let Some(session) = self.current.clone() {
            self.touch_summary(&session);
        }
        self.config.use_folder(folder);
        actions.push(Action::SaveConfig);
        // Its process runs in the folder it was started in.
        if let Some(session) = self.current.clone() {
            self.close_idle(&session, actions);
        }
        // The agent's next session starts where this one works.
        if let Some(mut agent) = self.selected_agent().cloned() {
            folder.clone_into(&mut agent.workdir);
            self.store_agent(agent, actions);
        }
    }

    /// A folder was picked for the session (or the picker was cancelled).
    pub fn folder_picked(&mut self, folder: Option<String>, actions: &mut Vec<Action>) {
        if let Some(folder) = folder {
            self.set_folder(&folder, actions);
        }
    }

    /// A picture was picked for the agent editor (or the picker was cancelled).
    pub fn picture_picked(&mut self, picture: Option<String>) {
        if let (Some(Modal::Agent(form)), Some(picture)) = (&mut self.modal, picture) {
            form.set_picture(&picture);
        }
    }

    /// Selects `agent` and opens its latest session (or an empty one).
    fn select_agent(&mut self, agent: &str, actions: &mut Vec<Action>) {
        self.choose_agent(agent, actions);
        if let Some(latest) = self.latest_session(agent).map(|session| session.id.clone()) {
            self.open_session(&latest, actions);
        } else {
            self.current = None;
            self.want_models_in_use(actions);
        }
    }

    /// Makes `agent` the selected one, with where its next session would start. Which of its
    /// sessions is open is the caller's to say.
    fn choose_agent(&mut self, agent: &str, actions: &mut Vec<Action>) {
        (self.menu, self.renaming, self.leading) = (None, None, false);
        if self.agent.as_deref() != Some(agent) {
            // A call is with one agent: choosing another hangs up.
            self.end_call(actions);
            self.agent = Some(agent.to_owned());
            self.config.last_agent = Some(agent.to_owned());
            actions.push(Action::SaveConfig);
        }
        self.pending_folder = self.selected_agent().map(|agent| agent.workdir.clone()).unwrap_or_default();
        self.pending_worktree = self.selected_agent().is_some_and(|agent| agent.worktree);
    }

    /// Where the user is: the open session of the selected agent, with the subagent open in its
    /// conversation's place. `None` on the empty page of a session yet to start.
    fn place(&self) -> Option<(&str, &str, Option<&str>)> {
        let (agent, session) = (self.agent.as_deref()?, self.current.as_deref()?);
        Some((agent, session, self.threads.get(session).and_then(|thread| thread.sub.as_deref())))
    }

    /// Tells the history where the user is. Called every frame: a place is only made when it is
    /// another one than the last.
    fn mark_place(&mut self) {
        let same = match self.place() {
            Some((agent, session, sub)) => self.history.is_at(agent, session, sub),
            None => self.history.is_nowhere(),
        };
        if !same {
            let now = self.place().map(|(agent, session, sub)| history::Place {
                agent: agent.to_owned(),
                session: session.to_owned(),
                sub: sub.map(str::to_owned),
            });
            self.history.see(now);
        }
    }

    /// The mouse's back (`back`) or forward button, or the keys that do the same: goes to the
    /// session looked at before, or the one come back from. With a menu or a window over the page,
    /// back puts that away first, as Esc does.
    pub fn travel(&mut self, back: bool, actions: &mut Vec<Action>) {
        if self.menu.is_some() || self.modal.is_some() {
            if back && self.menu.take().is_none() {
                self.modal = None;
            }
            return;
        }
        // A call is with the session it is in: a thumb on the mouse does not hang up.
        if self.call.is_some() {
            return;
        }
        self.mark_place();
        let (agents, sessions) = (&self.agents, &self.sessions);
        let known = |place: &history::Place| {
            agents.iter().any(|agent| agent.id == place.agent)
                && sessions.iter().any(|session| session.id == place.session && session.agent == place.agent)
        };
        let Some(place) = self.history.step(back, known) else { return };
        self.confirm_delete = None;
        self.choose_agent(&place.agent, actions);
        self.open_session(&place.session, actions);
        // One whose messages are still being read shows them when they are in. A subagent that is no
        // longer in the conversation (it was cleared) is not opened: the conversation is.
        if let Some(thread) = self.threads.get_mut(&place.session).filter(|thread| thread.loaded) {
            let sub = place.sub.filter(|id| thread.has_agent(id));
            if thread.sub != sub {
                thread.open_agent(sub);
            }
        }
        let now = self.place().map(|(agent, session, sub)| history::Place {
            agent: agent.to_owned(),
            session: session.to_owned(),
            sub: sub.map(str::to_owned),
        });
        self.history.arrive(now);
    }

    /// Opens a saved session, reading its messages if they are not in
    /// memory. It shows the provider, model and effort it was left with at
    /// once: the sidebar knows them.
    fn open_session(&mut self, session: &str, actions: &mut Vec<Action>) {
        (self.menu, self.renaming) = (None, None);
        // The process of the one being left stays up a while (`warm.rs`): coming back answers at once.
        self.remember(session, actions);
        (self.current, self.leading) = (Some(session.to_owned()), false);
        self.want_models_in_use(actions);
    }

    /// Asks for the models of the provider the open session (or the next
    /// one) thinks through, which may be another than its agent's own.
    fn want_models_in_use(&mut self, actions: &mut Vec<Action>) {
        if let Some(connection) = self.agent_in_use().and_then(|agent| self.connection(&agent)) {
            self.want_models(&connection, actions);
        }
    }

    /// Starts over with the selected agent: the next message begins a
    /// session, in the folder the one being left worked in.
    fn new_session(&mut self) {
        self.renaming = None;
        // A lead has no folder itself: the session after it starts where the agent's do.
        let from_lead = self.current.is_some() && self.on_lead();
        self.leading = false;
        if let Some(previous) = self.current.take()
            && let Some(thread) = self.threads.get(&previous)
        {
            // Where the one being left worked: for one in a worktree, the folder that stands for.
            self.pending_folder = thread.session.origin();
            self.pending_worktree = thread.session.worktree.is_some();
        }
        if from_lead {
            self.pending_folder = self.selected_agent().map(|agent| agent.workdir.clone()).unwrap_or_default();
            self.pending_worktree = self.selected_agent().is_some_and(|agent| agent.worktree);
        }
    }

    /// Asks for an API `connection`'s models unless they are known already.
    fn want_models(&mut self, connection: &Connection, actions: &mut Vec<Action>) {
        // An account's models come from its agent, with what else it says of itself.
        if connection.kind.is_account() || self.models.contains_key(&connection.id) {
            return;
        }
        self.models.insert(connection.id.clone(), Models::Loading);
        actions.push(Action::LoadModels(Box::new(connection.clone())));
    }

    /// A model list arrived (or failed) for the connection `id`.
    pub fn models_loaded(&mut self, connection: &str, result: Result<Vec<Model>, Error>) {
        let models = match result {
            Ok(models) => Models::Ready(models),
            Err(e) => Models::Failed(e.to_string()),
        };
        self.models.insert(connection.to_owned(), models);
    }

    /// The model called `model` on `connection`, with its prices and context
    /// window, when the provider listed it.
    fn model_info(&self, connection: &str, model: &str) -> Option<&Model> {
        match self.models.get(connection) {
            Some(Models::Ready(models)) => models.iter().find(|m| m.id == model),
            _ => None,
        }
    }

    /// A session's messages were read from disk. What the user sent while
    /// they were being read goes now.
    pub fn session_loaded(&mut self, session: &str, result: Result<Session, Error>, actions: &mut Vec<Action>) {
        match result {
            Ok(loaded) => {
                let Some(thread) = self.threads.get_mut(session).filter(|thread| !thread.loaded) else { return };
                // Who steers it, and whose it is, may have changed while it was being read.
                let Session { agent, led, .. } = std::mem::replace(&mut thread.session, loaded);
                if thread.session.led != led {
                    thread.session.led = led;
                    actions.push(Action::SaveSession(Box::new(thread.session.clone())));
                }
                thread.loaded = true;
                thread.touch();
                if thread.session.agent != agent {
                    self.change_agent(session, &agent, actions);
                }
                let Some(thread) = self.threads.get_mut(session) else { return };
                let waiting = std::mem::take(&mut thread.queued);
                if self.current.as_deref() == Some(session) {
                    self.want_models_in_use(actions);
                }
                for message in waiting {
                    self.pass_on(session, message, actions);
                }
                self.lead_loaded(session, actions);
            }
            Err(e) => {
                let waiting = self.threads.remove(session).map(|thread| thread.queued).unwrap_or_default();
                if self.current.as_deref() == Some(session) {
                    self.current = None;
                    self.show_draft();
                } else {
                    self.composer.show(session);
                }
                self.notify(format!("That session could not be opened: {e}"));
                // What was written for it is not lost: it is back in the message box, or there once the user
                // comes back to the session.
                self.give_back(waiting);
                self.show_draft();
            }
        }
    }

    /// Sessions whose messages hold the searched text were found.
    pub fn search_results(&mut self, generation: u64, hits: Vec<SearchHit>) {
        if let Some(Modal::Spotlight(spotlight)) = &mut self.modal {
            spotlight.found(generation, hits);
        }
    }

    /// Opens the statistics and has every session read for them, and every
    /// account asked where its plan's limits stand.
    fn open_stats(&mut self, actions: &mut Vec<Action>) {
        self.modal = Some(Modal::Stats(Box::default()));
        actions.push(Action::LoadStats);
        self.check_every_account(actions);
    }

    /// Every session's usage was read, for the statistics.
    pub fn stats_loaded(&mut self, ledger: Ledger) {
        if let Some(Modal::Stats(stats)) = &mut self.modal {
            stats.loaded(ledger);
        }
    }

    /// Does what a result of the spotlight stands for.
    fn run_target(&mut self, target: Target, actions: &mut Vec<Action>) {
        match target {
            Target::Session { agent, session, find } => {
                self.open_found(&agent, &session, actions);
                // Found by what was said in it: the conversation opens where that stands.
                if !find.is_empty()
                    && let Some(thread) =
                        self.threads.get_mut(&session).filter(|_| self.current.as_deref() == Some(&session))
                {
                    thread.open_find(&find, false, true);
                }
            }
            Target::Agent(agent) => self.select_agent(&agent, actions),
            Target::NewSession => self.new_session(),
            Target::NewAgent => self.modal = Some(Modal::Agent(Box::new(AgentForm::new(None)))),
            Target::Stats => self.open_stats(actions),
            Target::Settings => {
                self.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::General))));
            }
            Target::Panel => self.toggle_panel(actions),
            Target::Streamer => self.toggle_streamer(actions),
        }
    }

    /// Ends the renaming of the open session, with the new title when
    /// `keep` (and there is one), with the old one otherwise.
    fn finish_rename(&mut self, keep: bool, actions: &mut Vec<Action>) {
        let Some(editor) = self.renaming.take() else { return };
        let title = editor.text().split_whitespace().collect::<Vec<_>>().join(" ");
        let Some(thread) = self
            .thread_mut()
            .filter(|thread| keep && thread.loaded && !title.is_empty() && thread.session.title != title)
        else {
            return;
        };
        thread.session.title.clone_from(&title);
        thread.session.named = true;
        actions.push(Action::SaveSession(Box::new(thread.session.clone())));
        let id = thread.session.id.clone();
        if let Some(summary) = self.sessions.iter_mut().find(|summary| summary.id == id) {
            summary.title = title;
        }
    }

    /// Sends `text`, with the `files` that go with it, to the selected agent
    /// in the open session, starting one if none is open. `spoken` when it
    /// was said on a call. While the agent works, a typed message waits to
    /// be read at its next step (`queue.rs`).
    fn send(&mut self, text: &str, spoken: bool, files: Vec<String>, actions: &mut Vec<Action>) {
        let text = text.trim();
        if text.is_empty() && files.is_empty() {
            return;
        }
        let session = match self.current.clone() {
            Some(session) => session,
            // Nothing to clear, and no session for a message that cannot go anywhere yet.
            None if text == "/clear" => return,
            None => {
                let Some(agent) = self.selected_agent().cloned() else { return };
                if self.ready(agent.clone()).is_none() {
                    self.give_back(vec![(text.to_owned(), spoken, files)]);
                    return;
                }
                let mut session = Session::new(&agent.id);
                if self.leading {
                    // It is a lead from its first moment: that is said to it once, and is what tools it has.
                    session.lead = Some(Lead::default());
                    (session.title, session.named) = ("Lead".to_owned(), true);
                } else {
                    session.workdir.clone_from(&self.pending_folder);
                    // Asked for here, made when the message goes.
                    session.worktree = self.pending_worktree.then(atroxabot_core::Worktree::default);
                }
                // It keeps the model and effort it starts with.
                session.keep_choice(&agent);
                let id = session.id.clone();
                self.sessions.insert(0, session.summary());
                self.threads.insert(id.clone(), Thread::new(session));
                (self.current, self.leading) = (Some(id.clone()), false);
                id
            }
        };
        if let Some(call) = &mut self.call {
            call.hold = false;
            if spoken {
                call.session.clone_from(&session);
            }
        }
        // What the user sends is what happens next, not going on by itself after a usage limit.
        self.cancel_resume(&session);
        self.user_writes(&session, actions);
        let Some(thread) = self.threads.get_mut(&session) else { return };
        // What the user sends is for the conversation: a subagent open in its place gives way to it.
        if thread.sub.is_some() {
            thread.open_agent(None);
        }
        self.pass_on(&session, (text.to_owned(), spoken, files), actions);
    }

    /// Sends `message` in `session` as soon as it can go: now, at the working agent's next step, once the
    /// turn has stopped, or once the session's messages are read, never over them.
    fn pass_on(&mut self, session: &str, message: Queued, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session) else { return };
        let (text, spoken, files) = &message;
        if !thread.loaded || (thread.busy && (*spoken || thread.stopping)) {
            thread.queued.push(message);
        } else if thread.busy && text == "/clear" {
            self.stop_session(session, actions);
            if let Some(thread) = self.threads.get_mut(session) {
                thread.queued.push(message);
            }
        } else if thread.busy {
            let (text, _, files) = message;
            self.follow_up(session, &text, files, actions);
        } else if !self.send_to(session, text, files, (*spoken, false), actions)
            && self.current.as_deref() == Some(session)
        {
            self.give_back(vec![message]);
        }
    }

    /// Puts what the user typed of `messages`, which did not go, back in the message box, before what is
    /// being written there.
    fn give_back(&mut self, messages: Vec<Queued>) {
        for (text, _, files) in messages.into_iter().rev().filter(|(_, spoken, _)| !spoken) {
            self.composer.restore(&text, files);
        }
    }

    /// Why `agent` cannot answer now, as the user is told: its provider is gone, is not installed or signed
    /// in, or has no model picked. `None` when nothing is known to be in the way.
    fn held_up(&self, agent: &Agent) -> Option<String> {
        let Some(connection) = self.connection(agent) else {
            return Some(format!("{}'s provider no longer exists. Pick another in the top bar.", agent.name));
        };
        let (missing, signed_out) = match connection.kind {
            ConnectionKind::ClaudeAgent => match self.claude.get(&connection.id) {
                Some(Account::Missing) => (true, false),
                Some(Account::Ready(info)) => (false, info.account.email.is_empty()),
                _ => (false, false),
            },
            ConnectionKind::Codex => match self.codex.get(&connection.id) {
                Some(CodexAccount::Missing) => (true, false),
                Some(CodexAccount::Ready(info)) => (false, info.account.is_none() && info.requires_auth),
                _ => (false, false),
            },
            ConnectionKind::Antigravity | ConnectionKind::Grok => match self.acp.get(&connection.id) {
                Some(AcpAccount::Missing) => (true, false),
                Some(AcpAccount::Ready(info)) => (false, !info.signed_in),
                _ => (false, false),
            },
            ConnectionKind::ClaudeApi | ConnectionKind::OpenAi => (false, false),
        };
        if missing {
            let tool = match connection.kind {
                ConnectionKind::ClaudeAgent => "Claude Code",
                ConnectionKind::Codex => "Codex",
                other => other.label(),
            };
            return Some(format!("{tool} is not installed: install it in Settings, Providers."));
        }
        if signed_out {
            return Some(format!("{} is not signed in. Sign in under Settings, Providers.", connection.name));
        }
        let unpicked = connection.kind == ConnectionKind::OpenAi
            && agent.model.is_empty()
            && self.model_choices(&connection).is_empty();
        unpicked.then(|| format!("Pick a model for {} first: the model menu is under the message box.", agent.name))
    }

    /// The agent ready to answer, with the model and effort it answers
    /// with, and its connection; `None` (with a notice) when it cannot.
    fn ready(&mut self, mut agent: Agent) -> Option<(Agent, Connection)> {
        let (connection, why) = (self.connection(&agent), self.held_up(&agent));
        if let Some(why) = why {
            self.notify(why);
            return None;
        }
        let connection = connection?;
        // A Claude account answers with the model the message box shows, whatever its own settings say.
        if connection.kind == ConnectionKind::ClaudeAgent {
            agent.model = self.claude_model(&connection, &agent.model);
        }
        // An API needs a model named: the provider's first, when the agent names none.
        if agent.model.is_empty() && !connection.kind.is_account() {
            let first = self.model_choices(&connection).into_iter().next();
            agent.model = first.map_or_else(|| DEFAULT_CLAUDE.to_owned(), |first| first.value);
        }
        // It thinks as hard as was chosen, or as its model usually does.
        agent.effort =
            Self::effort_in_use(connection.kind, &self.model_in_use(&connection, &agent.model), &agent.effort);
        Some((agent, connection))
    }

    /// Starts a turn in `session`, whose agent is free, answering `text`
    /// and the `files` that go with it: `spoken` when it was said on a call,
    /// `interrupted` when the agent was stopped for it. Returns whether it
    /// went (a notice says why not).
    fn send_to(
        &mut self,
        session: &str,
        text: &str,
        files: &[String],
        (spoken, interrupted): (bool, bool),
        actions: &mut Vec<Action>,
    ) -> bool {
        self.dispatch(session, &Outgoing { text, files, spoken, interrupted, ..Outgoing::default() }, actions)
    }

    /// Starts a turn in `session`, whose agent is free, answering `out`. Returns whether it went (a
    /// notice says why not).
    fn dispatch(&mut self, session: &str, out: &Outgoing, actions: &mut Vec<Action>) -> bool {
        let Outgoing { text, files, by, spoken, interrupted, .. } = *out;
        let typed = by.is_user();
        // The app's own command; every other one is the provider's to run. Only the user gives commands.
        if text == "/clear" && typed {
            self.clear_session(session, actions);
            return true;
        }
        // A skill named without the plugin it is of goes by its full name, as the list of commands writes it.
        let open = typed && self.current.as_deref() == Some(session);
        let named = if open { self.full_command(text) } else { None };
        let text = named.as_deref().unwrap_or(text);
        // Nothing is sent in a session whose messages are not in memory: it would be saved without them.
        let Some(thread) = self.threads.get(session).filter(|thread| thread.loaded) else { return false };
        // A session that names no agent is the selected one's.
        let owner = Some(thread.session.agent.as_str()).filter(|agent| !agent.is_empty()).or(self.agent.as_deref());
        let Some(mut agent) = self.agents.iter().find(|agent| Some(agent.id.as_str()) == owner).cloned() else {
            return false;
        };
        self.apply_choice(&thread.session, &mut agent);
        let chosen = agent.clone();
        let is_lead = thread.session.lead.is_some();
        if self.hands_on(&agent.connection) {
            if is_lead {
                let on = self.connection(&agent).map(|connection| connection.name).unwrap_or_default();
                self.notify(format!(
                    "{on} is only for messages you write yourself, so it cannot run a lead. Pick another provider in \
                     the top bar."
                ));
                return false;
            }
            // Its maker's terms want a person behind every message: none but the user's own goes there.
            if !typed {
                return false;
            }
        }
        let Some((agent, connection)) = self.ready(agent) else { return false };
        // A command goes as it is, with nothing before it: the news of its sessions waits for the turn's end.
        let news = is_lead && typed && !queue::is_command(text);
        let news = if news {
            let named = self.mentioned(session, text);
            [self.lead_note(session), named]
                .into_iter()
                .filter(|note| !note.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        } else {
            String::new()
        };
        if is_lead {
            self.want_lead_models(actions);
        }
        let compact = typed && text.split_whitespace().next() == Some("/compact");
        if compact && connection.kind == ConnectionKind::Codex {
            self.wake(session, actions);
            self.notify(format!(
                "{} summarises the conversation by itself when its context fills up.",
                connection.name
            ));
            return true;
        }
        // An API session is summarised by the app itself: no message joins the conversation.
        if compact && !connection.kind.is_account() {
            let model = self.model_info(&connection.id, &agent.model).cloned();
            let Some(thread) = self.threads.get_mut(session).filter(|thread| thread.loaded) else { return false };
            thread.begin_turn();
            actions.push(Action::Compact {
                agent: Box::new(agent),
                connection: Box::new(connection),
                model: model.map(Box::new),
                session: Box::new(thread.session.clone()),
            });
            return true;
        }
        // A skill named the way Claude Code takes one: an API agent is told to load it.
        let command = text.strip_prefix('/').filter(|_| typed);
        let skill = command.and_then(|rest| rest.split_whitespace().next()).filter(|name| {
            !connection.kind.is_account() && self.skills.installed.iter().any(|skill| skill.name == *name)
        });
        let skill_note =
            skill.map(|name| format!("(The user asks for the skill `{name}`: load it with the `skill` tool first.)"));
        let model = self.model_info(&connection.id, &agent.model).cloned();
        let thinks_with = self.thinks_with(&connection, &agent);
        // Where a lead's sessions work now is what it reads without asking.
        let reach = if is_lead { self.folders_of(&agent) } else { Vec::new() };
        let Some(thread) = self.threads.get_mut(session) else { return false };
        let going_on = self.going_on;
        // The agent is told once when a call begins and once when it is over.
        let announced = typed && self.call.as_mut().is_some_and(|call| std::mem::replace(&mut call.announced, true));
        let call_note = match (spoken, announced, self.was_on_call) {
            _ if going_on || !typed => "",
            (true, false, _) => CALL_STARTED,
            (false, _, true) => CALL_ENDED,
            _ => "",
        };
        if !going_on && typed {
            self.was_on_call = spoken;
        }
        // An engine keeps the instructions a conversation began with: one that was another agent's, or whose
        // agent was rewritten, is told so here. A command goes as it is, and the message after it says it.
        let foreign = thread.session.remote.is_empty() || thread.session.account != connection.id;
        let fresh = if connection.kind.is_account() { foreign } else { thread.session.system.is_empty() };
        let introduced = if queue::is_command(text) && connection.kind.is_account() && !fresh {
            String::new()
        } else {
            thread.session.introduce(&agent, fresh)
        };
        let stopped_note = if interrupted && typed { Self::interrupting_note(connection.kind, text) } else { "" };
        // A command (`/compact`) must come first to run: it goes as it is.
        let limit_note = if going_on && !text.trim_start().starts_with('/') { limits::GO_ON } else { "" };
        let skill_note = skill_note.as_deref().unwrap_or_default();
        let note = [introduced.as_str(), news.as_str(), out.note, call_note, stopped_note, limit_note, skill_note]
            .into_iter()
            .filter(|note| !note.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        // Going on by itself with nothing of the user's: an account is only told to; an API is asked in words.
        let quiet = going_on && text.is_empty() && connection.kind.is_account();
        let text = if going_on && text.is_empty() && !quiet { "Carry on from where you left off." } else { text };
        let mut sent = match (note.is_empty(), text.is_empty()) {
            (true, _) => text.to_owned(),
            (false, true) => note.clone(),
            (false, false) => format!("{note}\n\n{text}"),
        };
        if going_on {
            // A line in the conversation says why it went on, and with which account.
            let ran_on = &thread.session.account;
            let text = if ran_on.is_empty() || *ran_on == connection.id {
                "The usage limit lifted · going on".to_owned()
            } else {
                let former = self.config.connection(ran_on).map(|former| former.name).unwrap_or_default();
                format!("{former} is out of usage · going on with {}", connection.name)
            };
            thread.session.entries.push(atroxabot_core::Entry::Note { text });
        }
        thread.session.reach = reach;
        // An account that never saw this conversation is told what was said.
        if connection.kind.is_account() && foreign {
            let earlier = thread.session.digest(TAKEOVER_BUDGET);
            if !earlier.is_empty() {
                let now = if typed { "(Now the user says:)" } else { "(Now:)" };
                sent = format!(
                    "(You are taking over a conversation. What was said so far:)\n\n{earlier}\n\n{now}\n\n{sent}"
                );
            }
            // A process may still run on the account it started with (it was
            // busy when the account was switched): this message, and the
            // limits it reports, belong to the new one, which starts its own.
            if !thread.session.account.is_empty() && thread.session.account != connection.id {
                thread.background_lost();
                actions.push(Action::CloseLive(session.to_owned()));
            }
            thread.session.remote.clear();
            thread.session.account.clone_from(&connection.id);
        }
        // A turn elsewhere is one the account's own conversation misses: the account takes the session over
        // again when it comes back, and a process still there (it was at work when the session left) goes.
        if !connection.kind.is_account() && !thread.session.remote.is_empty() {
            thread.session.remote.clear();
            if thread.live {
                thread.background_lost();
                actions.push(Action::CloseLive(session.to_owned()));
            }
        }
        // A session that kept no provider (or whose provider is gone) keeps what it answers with now.
        if thread.session.provider != chosen.connection {
            thread.session.keep_choice(&chosen);
        }
        // A line in the conversation says where the user had it think with something else. Going on after
        // a usage limit has said so above.
        let was_on = thread.session.sent_with.as_ref().map(|before| before.provider.clone());
        if thread.session.sends_with_another() && !going_on {
            let moved = was_on.is_some_and(|before| before != connection.id);
            let text = if moved {
                format!("{} · {thinks_with} from here", connection.name)
            } else {
                format!("{thinks_with} from here")
            };
            thread.session.entries.push(atroxabot_core::Entry::Note { text });
        }
        thread.sent_on.clone_from(&connection.id);
        // An account's process takes another model or effort as it runs (the app asks it to); whether it
        // guesses the next message it keeps from its start, so another choice there needs a new one.
        let guesses = connection.kind == ConnectionKind::ClaudeAgent && !self.config.hide_suggestions;
        if connection.kind.is_account() && thread.guessing.is_some_and(|guessing| guessing != guesses) {
            // What it runs in the background goes with it.
            thread.background_lost();
            actions.push(Action::CloseLive(session.to_owned()));
        }
        thread.guessing = Some(guesses);
        thread.live = connection.kind.is_account();
        if !quiet {
            thread.began = thread.session.entries.len();
        }
        if quiet {
            thread.session.updated = unix_now();
        } else if typed {
            thread.session.prompt(text, &note);
            thread.session.attach(files);
        } else {
            thread.session.told(by, text, &note);
        }
        // What is not the user's does not take the view along from where they read.
        let follow = thread.follow;
        thread.begin_turn();
        thread.follow = follow || typed;
        actions.push(Action::SaveSession(Box::new(thread.session.clone())));
        actions.push(Action::Send {
            agent: Box::new(agent),
            connection: Box::new(connection),
            model: model.map(Box::new),
            session: Box::new(thread.session.clone()),
            text: sent,
        });
        self.touch_summary(session);
        true
    }

    /// Opens a session of its own that takes the open one's conversation up
    /// to `cut` ([`Session::fork_at`]): the same agent's, first in its list,
    /// while the open one stays as it is. Cut before a message of the
    /// user's, that message is put in the message box to be written again;
    /// before the first one, it starts a session as any first message does.
    fn fork(&mut self, cut: Cut, actions: &mut Vec<Action>) {
        let Some(source) = self.current.clone() else { return };
        // Claude Code copies its own record of a conversation; any other account is told what was said.
        let copies = self
            .agent_of(&source)
            .and_then(|agent| self.connection(&agent))
            .is_some_and(|connection| connection.kind == ConnectionKind::ClaudeAgent);
        let Some(thread) = self.threads.get(&source).filter(|thread| thread.loaded) else { return };
        let (end, again) = match cut {
            Cut::After(index) => (index + 1, None),
            Cut::Before(index) => match thread.session.entries.get(index) {
                Some(atroxabot_core::Entry::User { text, files, by, .. }) if *by != Sender::App => {
                    (index, Some((text.clone(), files.clone())))
                }
                _ => return,
            },
        };
        let fork = thread.session.fork_at(end, copies);
        if fork.entries.is_empty() {
            self.new_session();
        } else {
            let id = fork.id.clone();
            self.sessions.insert(0, fork.summary());
            actions.push(Action::SaveSession(Box::new(fork.clone())));
            self.threads.insert(id.clone(), Thread::new(fork));
            self.open_session(&id, actions);
        }
        self.show_draft();
        if let Some((text, files)) = again {
            self.composer.restore(&text, files);
        }
    }

    /// `/clear`: the session keeps its place, its name in the sidebar and
    /// its folder, and starts over: its messages are deleted and the agent
    /// begins with an empty context (a Claude account's process too). A
    /// title the user gave it stays; one taken from the first message goes,
    /// so the next message names it again.
    fn clear_session(&mut self, session: &str, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session).filter(|thread| thread.loaded && !thread.busy) else {
            return;
        };
        let old = &thread.session;
        let fresh = Session {
            id: old.id.clone(),
            agent: old.agent.clone(),
            title: if old.named { old.title.clone() } else { String::new() },
            named: old.named,
            created: old.created,
            workdir: old.workdir.clone(),
            worktree: old.worktree.clone(),
            window: old.window,
            provider: old.provider.clone(),
            model: old.model.clone(),
            effort: old.effort.clone(),
            lead: old.lead,
            led: old.led.clone(),
            ..Session::new(&old.agent)
        };
        let desk = std::mem::take(&mut thread.desk);
        *thread = Thread::new(fresh);
        thread.desk = desk;
        actions.push(Action::CloseLive(session.to_owned()));
        // What the agent left running belongs to the conversation that is gone.
        actions.push(Action::StopJobs(session.to_owned()));
        actions.push(Action::SaveSession(Box::new(thread.session.clone())));
        self.touch_summary(session);
    }

    /// Refreshes the sidebar's entry for `session` from its messages. It
    /// stays where it is: sessions at work must not trade places.
    fn touch_summary(&mut self, session: &str) {
        // One still being read has no messages to sum up yet.
        let loaded = self.threads.get(session).filter(|thread| thread.loaded);
        let Some(summary) = loaded.map(|thread| thread.session.summary()) else { return };
        match self.sessions.iter_mut().find(|known| known.id == session) {
            Some(known) => *known = summary,
            None => self.sessions.insert(0, summary),
        }
    }

    /// The session of `agent` that changed last.
    fn latest_session(&self, agent: &str) -> Option<&SessionSummary> {
        self.sessions.iter().filter(|session| session.agent == agent).max_by_key(|session| session.updated)
    }

    /// Moves `session` to the `place`th spot among its agent's sessions, as a drag in the sidebar does.
    fn move_session(&mut self, session: &str, place: usize) {
        let Some(from) = self.sessions.iter().position(|s| s.id == session) else { return };
        let agent = &self.sessions[from].agent;
        // The lead has a place of its own, over the others.
        let others = self.sessions.iter().enumerate().filter(|(_, s)| s.agent == *agent && !s.lead);
        let mut spots = others.map(|(index, _)| index);
        // Taken out and put in where the one at that spot is: before it going up, after it going down.
        if let Some(to) = spots.clone().nth(place).or_else(|| spots.next_back())
            && to != from
        {
            let moved = self.sessions.remove(from);
            self.sessions.insert(to, moved);
        }
    }

    /// Why `session` cannot go to another agent now, for the user to read; `None` when it can. Only what is
    /// finished moves: whoever began a turn ends it, and what waits was written for them.
    fn stays(&self, session: &str) -> Option<&'static str> {
        let known = self.sessions.iter().find(|known| known.id == session)?;
        if self.call.as_ref().is_some_and(|call| call.session == session) {
            return Some("Hang up before you move the session you are talking in to another agent.");
        }
        let unfinished = |thread: &Thread| {
            thread.at_work()
                || !thread.asks.is_empty()
                || !thread.queued.is_empty()
                || !thread.follow_ups.is_empty()
                || thread.resume.is_some()
                || thread.desk.waits()
        };
        let waits = known.led.as_ref().is_some_and(|led| !led.waiting.is_empty());
        (waits || self.threads.get(session).is_some_and(unfinished))
            .then_some("That session is not finished. Move it to another agent once it is, or stop it first.")
    }

    /// Gives `session` to the agent `agent`, as the `place`th of its sessions: a drag onto it in the sidebar.
    /// It answers there from the next message on ([`Session::give_to`]), and where the session is open the
    /// user goes along. One that is not finished stays where it is, and the user is told why. Notes the agent
    /// it leaves made of its project stay with that agent.
    fn give_session(&mut self, session: &str, agent: &str, place: usize, actions: &mut Vec<Action>) {
        let known = self.sessions.iter().find(|known| known.id == session);
        if !known.is_some_and(|known| !known.lead && known.agent != agent) || !self.agents.iter().any(|a| a.id == agent)
        {
            return;
        }
        if let Some(why) = self.stays(session) {
            self.notify(why.to_owned());
            return;
        }
        let lead = self.lead_loses(session, What::Moved, actions);
        self.remember(session, actions);
        if let Some(known) = self.sessions.iter_mut().find(|known| known.id == session) {
            agent.clone_into(&mut known.agent);
            known.led = None;
        }
        match self.threads.get_mut(session) {
            Some(thread) if thread.loaded => self.change_agent(session, agent, actions),
            // The rest is done once its messages are in (`Shell::session_loaded`).
            Some(thread) => {
                agent.clone_into(&mut thread.session.agent);
                thread.session.led = None;
            }
            None => {}
        }
        self.history.moved(session, agent);
        self.move_session(session, place);
        self.keep_order(actions);
        if self.current.as_deref() == Some(session) {
            self.choose_agent(agent, actions);
        }
        // The room it took is another's.
        if let Some(lead) = lead {
            self.pump(&lead, actions);
        }
    }

    /// Has the read `session` be the agent `agent`'s, with nothing left of the one it was with: neither its
    /// process nor what the user allowed it.
    fn change_agent(&mut self, session: &str, agent: &str, actions: &mut Vec<Action>) {
        let Some(to) = self.agents.iter().find(|known| known.id == agent) else { return };
        let Some(thread) = self.threads.get(session) else { return };
        let from = self.agents.iter().find(|known| known.id == thread.session.agent);
        // One that never chose thinks with what its agent does: it goes on with that, not with the other's.
        let chosen = from.filter(|_| thread.session.provider.is_empty()).cloned();
        let (to, from) = (to.clone(), from.map(|from| from.name.clone()).unwrap_or_default());
        self.close_idle(session, actions);
        actions.push(Action::ForgetApprovals(session.to_owned()));
        let Some(thread) = self.threads.get_mut(session) else { return };
        if let Some(chosen) = chosen {
            thread.session.keep_choice(&chosen);
        }
        thread.session.give_to(&to, &from);
        thread.touch();
        actions.push(Action::SaveSession(Box::new(thread.session.clone())));
        self.touch_summary(session);
    }

    /// The sessions' order is the user's from now on: it is kept with the settings.
    fn keep_order(&mut self, actions: &mut Vec<Action>) {
        self.config.session_order = self.sessions.iter().map(|session| session.id.clone()).collect();
        actions.push(Action::SaveConfig);
    }

    /// Moves `agent` to the `place`th spot among the agents, as a drag in the sidebar does.
    fn move_agent(&mut self, agent: &str, place: usize) {
        let Some(from) = self.agents.iter().position(|a| a.id == agent) else { return };
        let moved = self.agents.remove(from);
        self.agents.insert(place.min(self.agents.len()), moved);
    }

    /// The agents' order is the user's from now on: it is kept with the settings.
    fn keep_agent_order(&mut self, actions: &mut Vec<Action>) {
        self.config.agent_order = self.agents.iter().map(|agent| agent.id.clone()).collect();
        actions.push(Action::SaveConfig);
    }

    /// Stops the open session's turn, and what it was saying. Asked again when the turn had its time to
    /// stop and did not, the turn ends here ([`Shell::abandon`]): Stop always ends a turn.
    fn stop(&mut self, actions: &mut Vec<Action>) {
        if let Some(session) = self.current.clone() {
            self.stop_session(&session, actions);
        }
    }

    /// The square of the message box: stops the open session's turn, or between turns the subagents that go
    /// on. Esc never stops those: their work is not lost to a key that puts so much else away.
    fn stop_what_works(&mut self, actions: &mut Vec<Action>) {
        match self.thread() {
            Some(thread) if !thread.busy => {
                for helper in thread.helpers() {
                    self.stop_task(&helper.id, actions);
                }
            }
            _ => self.stop(actions),
        }
    }

    /// Does the same for the turn of `session`, whichever is open.
    fn stop_session(&mut self, session: &str, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session).filter(|thread| thread.busy) else { return };
        if thread.stop_asked.is_some_and(|asked| asked.elapsed() >= STOP_PATIENCE) {
            self.abandon(session, actions);
            return;
        }
        // What was typed since it was first asked to stop is the user's to send, or not.
        let open = self.current.as_deref() == Some(session);
        let waiting = if open { std::mem::take(&mut thread.queued) } else { Vec::new() };
        thread.stopping = true;
        thread.stop_asked.get_or_insert_with(Instant::now);
        // A lead that is stopped stays so: news of its sessions waits for the user (`lead.rs`).
        thread.desk.halted = thread.session.lead.is_some();
        thread.desk.stopped_by_lead = false;
        "Stopping…".clone_into(&mut thread.status);
        actions.push(Action::Stop(session.to_owned()));
        if let Some(call) = self.call.as_mut().filter(|_| open) {
            call.hold = true;
            actions.push(Action::StopSpeaking);
            actions.push(Action::FinishReply);
        }
        self.give_back(waiting);
    }

    /// Ends the turn of `session` in the app, whatever runs it: the user asked it to stop, and it did not.
    /// Its engine is let go and no longer heard (an account's process is closed, and what it ran in the
    /// background with it; the next message starts another, which takes the conversation up again). What
    /// the turn wrote so far stays, and what waited goes where it does after any stop.
    fn abandon(&mut self, session: &str, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session).filter(|thread| thread.busy) else { return };
        // Asked for, however it came about; and nothing of the engine's own queue is still to come.
        (thread.stopping, thread.live, thread.more) = (true, false, 0);
        actions.push(Action::Abandon(session.to_owned()));
        self.agent_event(session, AgentEvent::TurnEnded { problem: None }, actions);
        if let Some(thread) = self.threads.get_mut(session)
            && thread.background_lost()
        {
            actions.push(Action::SaveSession(Box::new(thread.session.clone())));
        }
    }

    /// Whether Stop, pressed now, ends the open session's turn in the app: it was asked to stop a while ago.
    pub(super) fn stops_here(&self) -> bool {
        self.thread().is_some_and(|thread| {
            thread.busy && thread.stop_asked.is_some_and(|asked| asked.elapsed() >= STOP_PATIENCE)
        })
    }

    /// The user talked over the agent: its turn stops, and the rest of its
    /// reply stays unspoken. The call itself already went quiet.
    fn barge_in(&mut self, actions: &mut Vec<Action>) {
        let Some(call) = &mut self.call else { return };
        call.hold = true;
        if let Some(thread) = self.threads.get_mut(&call.session).filter(|thread| thread.busy) {
            thread.stopping = true;
            actions.push(Action::Stop(thread.session.id.clone()));
        }
    }

    /// Answers the request the open page shows: its session's oldest, or one its lead left to the user.
    fn decide(&mut self, verdict: Verdict, actions: &mut Vec<Action>) {
        if let Some((session, ask)) = self.facing_ask() {
            self.answer(&session, &ask.id, verdict, actions);
            self.tidy_cards();
        }
    }

    /// Answers the request `ask` of `session`.
    fn answer(&mut self, session: &str, ask: &str, verdict: Verdict, actions: &mut Vec<Action>) {
        let Some(thread) = self.threads.get_mut(session) else { return };
        let Some(at) = thread.asks.iter().position(|open| open.id == ask) else { return };
        let ask = thread.asks.remove(at);
        // A yes to an MCP server's page opens it (only an http(s) one opens).
        if !ask.link.is_empty() && matches!(verdict, Verdict::Allow | Verdict::AllowAlways) {
            actions.push(Action::OpenLink(ask.link.clone()));
        }
        // A no to a tool call means it never ran: it says so, rather than that it failed. (A question
        // put away is no tool call refused.)
        if matches!(verdict, Verdict::Deny(_) | Verdict::Refuse(_))
            && ask.tool != question::TOOL
            && let Some(call) = thread.session.find_tool(&ask.call)
        {
            call.denied = true;
        }
        // Where a no takes no reason along, the lead's goes as a message, read at the next step.
        let why = match &verdict {
            Verdict::Refuse(why) => Some(why.clone()),
            _ => None,
        };
        actions.push(Action::Decide { session: session.to_owned(), ask: ask.id, verdict });
        if let Some(why) = why.filter(|_| self.wordless(session)) {
            self.follow_up_by(session, Sender::Lead, &why, Vec::new(), actions);
        }
    }

    /// Whether the account that `session` thinks through takes no reason with a no.
    fn wordless(&self, session: &str) -> bool {
        let connection = self.agent_of(session).and_then(|agent| self.connection(&agent));
        connection.is_some_and(|connection| connection.kind == ConnectionKind::Codex || connection.kind.is_acp())
    }

    /// Something happened in the turn of `session`.
    pub fn agent_event(&mut self, session: &str, event: AgentEvent, actions: &mut Vec<Action>) {
        // Nothing of the conversation: told once a run, as every process that starts says it again.
        if let AgentEvent::Warning(text) = event {
            if self.warned.insert(text.clone()) {
                self.notify(text);
            }
            return;
        }
        // The lead has the app do something: it is told what came of it.
        if let AgentEvent::Host { id, name, input } = event {
            self.lead_call(session, id, &name, &input, actions);
            return;
        }
        let speaking = self.call.as_ref().is_some_and(|call| call.session == session && !call.hold);
        let suggesting = self.suggesting();
        let Some(thread) = self.threads.get_mut(session) else { return };
        // A reply that is taken back was spoken as it came, on a call: what is left to say of it is not.
        let unsay = speaking && matches!(event, AgentEvent::TakenBack) && thread.saying();
        thread.session.apply(&event);
        thread.heard(&event);
        // What it did may show in the repository: the side panel looks again while the turn goes on.
        let done = match &event {
            AgentEvent::Sub { event, .. } => event.as_ref(),
            event => event,
        };
        if self.current.as_deref() == Some(session)
            && let AgentEvent::ToolResult { id, .. } = done
            && let Some(name) = thread.session.find_tool(id).map(|call| call.name.clone())
        {
            self.git.tool_ran(&name);
        }
        // What a subagent's response used is logged too, apart: it is no reply of the session's.
        if let AgentEvent::Sub { event: inner, .. } = &event
            && let AgentEvent::ReplyEnded { model, usage, cost, .. } = inner.as_ref()
            && let Some(record) = used_apart(&thread.session, model, *usage, *cost)
        {
            actions.push(log_usage(record, thread, &self.agents, &self.config));
        }
        // So is what a guess at the next message used: tokens of the account's, and no response to count.
        if let AgentEvent::Guessed { model, usage } = &event
            && let Some(record) = used_apart(&thread.session, model, *usage, 0.0)
        {
            actions.push(log_usage(Record { part: true, ..record }, thread, &self.agents, &self.config));
        }
        // And what a request that is no reply used (one that summarised the conversation): no response to count.
        if let AgentEvent::Aside { model, usage, cost } = &event
            && let Some(record) = used_apart(&thread.session, model, *usage, *cost)
        {
            actions.push(log_usage(Record { part: true, ..record }, thread, &self.agents, &self.config));
        }
        // What a response used goes to the usage log, which outlives the session: a record, or one
        // for each model its turn's requests were counted for.
        if matches!(event, AgentEvent::ReplyEnded { .. }) {
            for record in Ledger::latest(&thread.session) {
                if record.input + record.output > 0 || !record.tools.is_empty() {
                    actions.push(log_usage(record, thread, &self.agents, &self.config));
                }
            }
        }
        // Claude Code started a turn by itself: a follow-up of its own queue, or a background task that ended.
        if !thread.busy && matches!(event, AgentEvent::Working | AgentEvent::ReplyStarted | AgentEvent::FollowUp { .. })
        {
            thread.begin_turn();
        }
        // One of the turns that were still to come has begun.
        if matches!(event, AgentEvent::Working | AgentEvent::ReplyStarted | AgentEvent::FollowUp { .. }) {
            thread.due = 0;
        }
        let (mut resend, mut give_back, mut send_waiting, mut out_of_usage) = (Vec::new(), false, None, false);
        // Messages that were asked for back when the turn that had them ended.
        let mut unread: Vec<queue::Waiting> = Vec::new();
        // The turn ended as it should: neither stopped, nor failed, nor out of usage.
        let mut ended_well = false;
        // What the user may need telling of while they look elsewhere, in the conversation's words.
        let mut news: Option<(Kind, String)> = None;
        // What its lead may need telling of (`lead.rs`): a request, or how its turn ended.
        let (mut asked, mut over) = (None, None);
        let ended = matches!(event, AgentEvent::TurnEnded { .. });
        match event {
            AgentEvent::Text(text) if speaking => actions.push(Action::Say(text)),
            AgentEvent::Permission(ask) => {
                news = Some(asked_for(&ask));
                thread.asks.push(ask.clone());
                asked = Some(ask);
            }
            AgentEvent::PermissionGone(id) => thread.asks.retain(|ask| ask.id != id),
            AgentEvent::Limits(limits) => {
                // They are those of the account the turn runs on.
                let account = thread.session.account.clone();
                thread.refused |= limits.status == "rejected" && thread.busy;
                merge_limits(self.limits.entry(account).or_default(), limits);
                actions.push(Action::SaveLimits(self.limits.clone()));
                return;
            }
            // Its usage limit stops the turn: what happens next is decided when it has ended.
            AgentEvent::LimitReached => thread.limited = true,
            AgentEvent::Status(status) => thread.status = status,
            // Entries moved: what was laid out of them is of others now.
            AgentEvent::Summarized(_) => thread.invalidate(),
            // The reply being written went, to be asked for again: only what was kept of it goes.
            AgentEvent::TakenBack => {
                thread.took_back();
                if unsay {
                    actions.push(Action::StopSpeaking);
                }
            }
            AgentEvent::Remote(_) => {
                actions.push(Action::SaveSession(Box::new(thread.session.clone())));
                // An Antigravity or Grok that opened a session said what the account offers now (its
                // models and their levels, after an update say), and that it is signed in: what is kept
                // of it is read again.
                let account = thread.session.account.clone();
                let acp = self.config.connection(&account).filter(|connection| connection.kind.is_acp());
                if let Some(connection) = acp
                    && self.acp_asked.insert(account)
                {
                    actions.push(Action::ProbeAcp { connection: Box::new(connection), fresh: false });
                }
            }
            // Claude Code says what its context holds after the turn, which saved the session already; a
            // command a turn left running says its result after the turn, into the reply that holds it.
            AgentEvent::Context(_) | AgentEvent::ToolResult { .. } if !thread.busy => {
                actions.push(Action::SaveSession(Box::new(thread.session.clone())));
            }
            // Taken in: it is in the conversation now.
            AgentEvent::FollowUp { id, .. } => thread.follow_ups.retain(|waiting| waiting.message.id != id),
            AgentEvent::Returned { id, back } => {
                self.returned(session, &id, back, actions);
                return;
            }
            AgentEvent::Queued(count) => thread.more = count,
            AgentEvent::Background { id, what, ended } => thread.background_task(id, what, ended),
            AgentEvent::Subagents(ids) => thread.subagents_at_work(ids),
            AgentEvent::Commands(commands) => {
                thread.commands = Some(commands);
                // A process that has not said which skills it lists is asked: a message that
                // starts with one of them is told from any other by that (`skills::loaded`).
                if atroxabot_core::skills::listed(&thread.session).next().is_none() {
                    actions.push(Action::AskContext(session.to_owned()));
                }
            }
            // Claude Code's list of models changes while the app runs (it fetches more of them after it
            // starts, and updates itself): the newest word on an account's is its latest session's.
            AgentEvent::Offer { models, version } => {
                let account = thread.session.account.clone();
                if let Some(Account::Ready(known)) = self.claude.get_mut(&account)
                    && !models.is_empty()
                {
                    known.models = models;
                    if !version.is_empty() {
                        known.version = version;
                    }
                    self.keep_models(&account, actions);
                }
            }
            // Only between turns: one that started since makes it stale.
            AgentEvent::Suggestion(text) if suggesting && !thread.busy => thread.suggestion = Some(text),
            AgentEvent::TurnEnded { problem } => {
                let (hurried, stopped) = (std::mem::take(&mut thread.hurry), thread.stopping);
                // The account's usage limit stopped it: its agent said so, or it was refused and the turn failed.
                let refused = std::mem::take(&mut thread.refused) && problem.is_some();
                let out = (std::mem::take(&mut thread.limited) || refused) && !stopped;
                if !out {
                    thread.tries = 0;
                }
                let took = thread.started.map_or(Duration::ZERO, |at| at.elapsed());
                let failed = problem.clone();
                ended_well = failed.is_none() && !stopped && !out;
                thread.end_turn(problem.clone());
                actions.push(Action::SaveSession(Box::new(thread.session.clone())));
                // A Claude account's process is asked what its context holds now (an API engine said so itself).
                actions.push(Action::AskContext(session.to_owned()));
                // The turn may have committed, or merged: how its worktree stands is read again.
                if let Some(worktree) = thread.session.worktree.clone().filter(atroxabot_core::Worktree::made) {
                    let job = atroxabot_core::worktree::Job::State { session: session.to_owned(), worktree };
                    actions.push(Action::Worktree(job));
                }
                if speaking {
                    actions.push(Action::FinishReply);
                }
                resend = std::mem::take(&mut thread.queued);
                thread.due = std::mem::take(&mut thread.more);
                if thread.due > 0 {
                    // Claude Code answers what was sent meanwhile next, in a turn of its own.
                    thread.begin_turn();
                } else {
                    // A turn the user stopped is no news to them, nor is a short one where the settings say
                    // so, nor a reply they are hearing on a call.
                    let short = speaking || took.as_secs() < u64::from(self.config.notifications.longer_than);
                    news = match (stopped, out, failed) {
                        (true, ..) => None,
                        (_, true, _) => Some((Kind::Limit, String::new())),
                        (_, _, Some(problem)) => Some((Kind::Failed, problem)),
                        (_, _, None) if short => None,
                        (_, _, None) => Some((Kind::Finished, last_words(&thread.session).to_owned())),
                    };
                    // What the turn did not take in was not read: it goes again, or back to the user.
                    unread = thread.take_asked();
                    thread.follow_ups.iter_mut().for_each(queue::Waiting::unsend);
                    if !out {
                        over = Some((stopped, problem));
                    }
                    // Stopped by the user, what the lead had sent is not theirs to get back. Stopped by the
                    // lead, what the user sent goes on.
                    let by_lead = thread.desk.stopped_by_lead;
                    if stopped && !hurried && !by_lead {
                        thread.follow_ups.retain(|waiting| waiting.message.by.is_user());
                    }
                    if out {
                        // What waits stays in the tray: it goes when the session goes on.
                        out_of_usage = true;
                    } else if !thread.follow_ups.is_empty() {
                        if stopped && !hurried && !by_lead {
                            give_back = true;
                        } else {
                            send_waiting = Some(hurried);
                        }
                    }
                }
            }
            AgentEvent::Disconnected(why) => {
                // The conversation says it only when a turn was cut short: the log keeps every unexpected end.
                if let Some(why) = why {
                    crate::log::error(format!("session {session}: the agent's process ended: {why}"));
                }
                actions.push(Action::CloseLive(session.to_owned()));
                thread.live = false;
                // Gone while a turn of its queue was to come: it never will.
                if thread.busy {
                    if !thread.stopping {
                        news = Some((Kind::Failed, "The agent's process stopped unexpectedly.".to_owned()));
                    }
                    over = Some((thread.stopping, Some("The agent's process stopped unexpectedly.".to_owned())));
                    thread.end_turn(Some("The agent's process stopped unexpectedly.".to_owned()));
                    (thread.more, thread.due) = (0, 0);
                    resend = std::mem::take(&mut thread.queued);
                    unread = thread.take_asked();
                    thread.follow_ups.iter_mut().for_each(queue::Waiting::unsend);
                }
                // What it ran in the background went with it: the conversation says so.
                if thread.background_lost() {
                    actions.push(Action::SaveSession(Box::new(thread.session.clone())));
                }
            }
            _ => {}
        }
        self.hand_back(session, unread);
        if give_back {
            self.restore_follow_ups(session);
        }
        self.touch_summary(session);
        // The turn may have changed files: the side panel reads the repository again.
        if ended && self.current.as_deref() == Some(session) {
            self.refresh_git(actions);
        }
        // It spent some of what its provider's account had left, where the provider tells that.
        if ended && let Some(provider) = self.threads.get(session).map(|thread| ran_on(thread, &self.agents)) {
            self.balance_spent(&provider);
        }
        if out_of_usage {
            self.limit_stopped(session, actions);
        }
        for message in resend {
            self.pass_on(session, message, actions);
        }
        if let Some(interrupted) = send_waiting {
            self.send_follow_ups(session, interrupted, actions);
        }
        // While its tools run, the agent is handed what the user sent meanwhile.
        self.hand_over(session, actions);
        if self.news_for_lead(session, asked.as_ref(), (over, out_of_usage), actions) {
            news = None;
        }
        if let Some((kind, said)) = news {
            self.tell(session, kind, &said, actions);
        }
        // Last, when it is known that nothing went on by itself: the account is asked what comes next.
        if ended_well && self.asks_for_a_guess(session) {
            actions.push(Action::Suggest(session.to_owned()));
        }
    }

    /// What just happened in `session`, for the lead that steers it: that it `asked` for something, or
    /// that its turn is `over` (whether it was stopped, and the problem it ended on), or stopped at a
    /// usage limit. And a lead that is free itself now is told what waits for it. Returns whether the
    /// user need not be told of it.
    fn news_for_lead(
        &mut self,
        session: &str,
        asked: Option<&atroxabot_core::Ask>,
        (over, out_of_usage): (Option<(bool, Option<String>)>, bool),
        actions: &mut Vec<Action>,
    ) -> bool {
        if let Some(ask) = asked {
            return self.lead_hears_ask(session, ask, actions);
        }
        if over.is_none() && !out_of_usage {
            return false;
        }
        self.keep_changes(session);
        // It went on by itself, with what was sent meanwhile or after the limit.
        let Some(thread) = self.threads.get(session).filter(|thread| !thread.busy) else { return false };
        if thread.session.lead.is_some() {
            let failed = matches!(&over, Some((false, Some(_)))) || out_of_usage;
            // Out of usage with nothing to wait for, news would only start turns the account refuses.
            if out_of_usage
                && thread.resume.is_none()
                && let Some(thread) = self.threads.get_mut(session)
            {
                thread.desk.halted = true;
            }
            self.leave_unsettled(session, actions);
            self.wake(session, actions);
            // A turn that ends while its sessions work, or while it waits for the user, is no news.
            return !failed && self.lead_waits(session);
        }
        if out_of_usage {
            if thread.resume.is_some() {
                // It goes on by itself later: the room it had is another's meanwhile.
                if let Some(lead) = self.steered(session) {
                    self.pump(&lead, actions);
                }
                return false;
            }
            return self.lead_hears_end(session, What::OutOfUsage, actions);
        }
        let (stopped, failed) = over.unwrap_or_default();
        let what = self.ended_as(session, stopped, failed);
        self.lead_hears_end(session, what, actions)
    }

    /// Whether the account of `session`, whose turn just ended well, is asked to guess the user's next
    /// message: a Codex account (Claude Code guesses by itself, and nothing is ever asked of Antigravity
    /// or Grok that a person did not send), while the setting is on, the session waits for the user with
    /// nothing in line, no call is on in it, and the account's plan has room left. A guess is a request
    /// on the account: one that would not be shown, or that takes from the last of a window, is not made.
    fn asks_for_a_guess(&self, session: &str) -> bool {
        let Some(thread) = self.threads.get(session) else { return false };
        let waits = thread.live && !thread.busy && thread.queued.is_empty() && thread.follow_ups.is_empty();
        let codex = self.config.connection(&thread.sent_on).is_some_and(|on| on.kind == ConnectionKind::Codex);
        let on_call = self.call.as_ref().is_some_and(|call| call.session == session);
        let now = unix_now();
        // A window that has started over since it was last said is not the one that was full.
        let full = |window: &LimitWindow| window.used >= GUESS_UNTIL && (window.resets == 0 || window.resets > now);
        let short = self
            .limits
            .get(&thread.session.account)
            .is_some_and(|limits| limits.status == "rejected" || limits.windows.iter().any(full));
        // Nobody is about to write in a session its lead steers, nor in a lead that waits for its own.
        let watched = self.steered(session).is_some() || self.lead_waits(session);
        self.suggesting() && waits && codex && !on_call && !short && !watched
    }

    /// Asks for the user to be told that `kind` happened in `session`, in the words `said`:
    /// unless the settings leave that kind out, or the session went on by itself meanwhile
    /// (with what was sent while it worked, or on another account).
    fn tell(&self, session: &str, kind: Kind, said: &str, actions: &mut Vec<Action>) {
        let settings = &self.config.notifications;
        let Some(thread) = self.threads.get(session) else { return };
        let waits = matches!(kind, Kind::Approval | Kind::Question);
        if !settings.says(kind.key()) || (thread.busy && !waits) {
            return;
        }
        let Some(agent) = self.agents.iter().find(|agent| agent.id == thread.session.agent) else { return };
        // The system shows it over whatever is streamed: in streamer mode it quotes nothing.
        let settings = Notifications { hide_text: settings.hide_text || self.config.streamer, ..settings.clone() };
        let notice = Notice::new(kind, (&agent.id, &agent.name), (session, &thread.session.title), said, &settings);
        actions.push(Action::Notify(notice));
    }

    /// Stores a changed agent; sessions of it that are idle start their
    /// account's process again with the new settings on the next message.
    fn update_agent(&mut self, agent: Agent, actions: &mut Vec<Action>) {
        let sessions: Vec<String> =
            self.threads.values().filter(|t| t.session.agent == agent.id).map(|t| t.session.id.clone()).collect();
        for session in sessions {
            self.close_idle(&session, actions);
        }
        self.store_agent(agent, actions);
    }

    /// Closes the process of `session` unless it is at work: what changed (its provider, its folder, its
    /// agent) is for another one, started with the next message.
    fn close_idle(&mut self, session: &str, actions: &mut Vec<Action>) {
        if let Some(thread) = self.threads.get_mut(session).filter(|thread| !thread.at_work()) {
            thread.live = false;
            actions.push(Action::CloseLive(session.to_owned()));
        }
    }

    /// Stores a changed agent and leaves the processes of its sessions be: for what they take as they run
    /// (another model or effort), and for what is one session's own (its provider, its folder).
    fn store_agent(&mut self, agent: Agent, actions: &mut Vec<Action>) {
        match self.agents.iter_mut().find(|a| a.id == agent.id) {
            Some(existing) => *existing = agent.clone(),
            None => self.agents.push(agent.clone()),
        }
        actions.push(Action::SaveAgent(Box::new(agent)));
    }

    /// Saves `agent` (new or changed) and selects it.
    fn save_agent(&mut self, mut agent: Agent, actions: &mut Vec<Action>) {
        agent.updated = unix_now();
        let id = agent.id.clone();
        match self.agents.iter().find(|old| old.id == id).cloned() {
            // Given another provider: the sessions it starts next think through it, with its model where
            // that provider offers it. The sessions it has keep their own.
            Some(old) if old.connection != agent.connection => {
                let to = std::mem::replace(&mut agent.connection, old.connection);
                (agent.model, agent.effort) = (old.model, old.effort);
                let agent = self.moved(agent, &to);
                if let Some(connection) = self.config.connection(&to) {
                    self.want_models(&connection, actions);
                }
                self.update_agent(agent, actions);
            }
            _ => self.update_agent(agent, actions),
        }
        self.select_agent(&id, actions);
    }

    /// Deletes an agent with all its sessions and everything it noted.
    fn delete_agent(&mut self, agent: &str, actions: &mut Vec<Action>) {
        // The lead first: with it there, the room one of its sessions leaves would be given to the next.
        let mut sessions: Vec<&SessionSummary> = self.sessions.iter().filter(|s| s.agent == agent).collect();
        sessions.sort_by_key(|session| !session.lead);
        let sessions: Vec<String> = sessions.into_iter().map(|session| session.id.clone()).collect();
        for session in sessions {
            // Uncommitted work in a worktree is not thrown away unseen: such a folder is kept and listed.
            self.delete_session(&session, false, actions);
        }
        self.agents.retain(|a| a.id != agent);
        actions.push(Action::DeleteAgent(agent.to_owned()));
        actions.push(Action::ForgetNotes { agent: agent.to_owned(), project: None });
        self.agent = None;
        self.current = None;
        match self.agents.first().map(|a| a.id.clone()) {
            Some(next) => self.select_agent(&next, actions),
            None => self.modal = Some(Modal::Agent(Box::new(AgentForm::new(None)))),
        }
    }

    /// The agent and the folder of `session` where it is the only session in that project of an
    /// agent that keeps notes: what the agent noted of the project goes with it (`core::notes`), and
    /// the armed delete button says so. `None` for a session without a folder, which has no project,
    /// and for one that is not known.
    pub(super) fn alone_in_project(&self, session: &str) -> Option<(&str, &str)> {
        // Sessions that could not be read are not listed: another of the agent's may be in the project.
        if self.unlisted {
            return None;
        }
        let own = self.sessions.iter().find(|known| known.id == session)?;
        // Only an agent that keeps notes loses any: with its memory off they stay, for when it is on again.
        if !self.agents.iter().any(|agent| agent.id == own.agent && agent.memory) {
            return None;
        }
        let project = notes::key(&own.folder);
        let shared = |other: &SessionSummary| {
            other.id != own.id && other.agent == own.agent && notes::key(&other.folder) == project
        };
        (!project.is_empty() && !self.sessions.iter().any(shared)).then_some((own.agent.as_str(), own.folder.as_str()))
    }

    /// Deletes a session and stops whatever it was doing. Its worktree
    /// goes with it: with its uncommitted changes when `discard` (the user
    /// was told of them), and kept as a folder to look at otherwise. So do
    /// its agent's notes on its project, where no other session of the
    /// agent is in it.
    fn delete_session(&mut self, session: &str, discard: bool, actions: &mut Vec<Action>) {
        if self.call.as_ref().is_some_and(|call| call.session == session) {
            self.end_call(actions);
        }
        let lead = self.lead_loses(session, What::Deleted, actions);
        actions.push(Action::Stop(session.to_owned()));
        actions.push(Action::CloseLive(session.to_owned()));
        actions.push(Action::DeleteSession(session.to_owned()));
        if let Some((agent, folder)) = self.alone_in_project(session) {
            actions.push(Action::ForgetNotes { agent: agent.to_owned(), project: Some(folder.to_owned()) });
        }
        let worktree = self.sessions.iter().find(|known| known.id == session).and_then(|known| known.worktree.clone());
        if let Some(worktree) = worktree {
            let job = atroxabot_core::worktree::Job::Remove { session: session.to_owned(), worktree, discard };
            actions.push(Action::Worktree(job));
        }
        self.worktrees.remove(session);
        self.threads.remove(session);
        self.sessions.retain(|s| s.id != session);
        self.composer.forget(session);
        if self.current.as_deref() == Some(session) {
            self.current = None;
        }
        // The room it took is another's.
        if let Some(lead) = lead {
            self.pump(&lead, actions);
        }
    }

    /// Opens the session `session` of `agent`, as from a search result or a notification.
    pub fn open_found(&mut self, agent: &str, session: &str, actions: &mut Vec<Action>) {
        if self.agents.iter().any(|a| a.id == agent) {
            self.select_agent(agent, actions);
            self.open_session(session, actions);
        }
    }

    /// The colour `agent` wears.
    fn color_of(agent: &Agent) -> Color {
        theme::agent_color(&agent.name, &agent.color)
    }

    /// How many cores what agents run leaves alone: as many as the settings say, but one, as they need one too.
    pub fn cores_free(&self) -> usize {
        (self.config.cores_free as usize).min(self.cores.saturating_sub(1))
    }

    /// What the settings call leaving `free` cores alone.
    fn cores_label(&self, free: usize) -> String {
        if free == 0 { "Off".into() } else { format!("{free} of {}", self.cores) }
    }

    /// Turns streamer mode on or off (see [`crate::veil`]).
    fn toggle_streamer(&mut self, actions: &mut Vec<Action>) {
        self.config.streamer = !self.config.streamer;
        actions.push(Action::SaveConfig);
    }

    /// Has the accent take the colour of the agent looked at, unless the user has it keep the theme's; it
    /// blends from the one to the other.
    fn wear_colour(&self, p: &mut Painter, ui: &mut Ui) {
        let own = p.theme;
        let agent = self.selected_agent().filter(|_| !self.config.plain_accent);
        let worn = agent.map_or(own, |agent| own.in_color(Self::color_of(agent)));
        p.theme.accent = ui.blend(id("accent"), worn.accent);
        p.theme.on_accent = ui.blend(id("on-accent"), worn.on_accent);
        p.theme.mark = ui.blend(id("mark"), worn.mark);
    }

    /// Draws the whole interface into `view`.
    pub fn draw(&mut self, p: &mut Painter, ui: &mut Ui, view: Rect, scheme: Scheme, actions: &mut Vec<Action>) {
        let own = p.theme;
        self.wear_colour(p, ui);
        let t = p.theme;
        self.mark_place();
        self.follow_speaker(actions);
        self.show_heard(ui, actions);
        // In streamer mode the text engine itself leaves out what is private, wherever it is drawn.
        if p.fonts.veil(self.config.streamer) {
            self.threads.values_mut().for_each(Thread::lay_out_again);
            if let Some(Modal::Diagram(chart)) = &mut self.modal {
                chart.lay_out_again();
            }
            if let Some(form) = &mut self.question {
                form.lay_out_again();
            }
        }
        // The window itself is the panel's colour: the frame is cleared to it (`App::frame`).
        let body = Rect::new(view.x, view.y + theme::TITLE_HEIGHT, view.w, view.h - theme::TITLE_HEIGHT);
        let sidebar = Rect::new(body.x, body.y, theme::SIDEBAR_WIDTH.min(body.w * 0.4), body.h);
        // The side panel takes its width from the session, where the window has it to give;
        // where it has not, the panel floats over the session, under its top bar.
        let room = body.w - sidebar.w - theme::GAP;
        let docked = room >= panel::WIDTH + 520.0;
        let side = if self.config.panel && docked { panel::WIDTH + theme::GAP } else { 0.0 };
        let canvas = Rect::new(sidebar.right(), body.y, room - side, body.h - theme::GAP);
        let floating = (self.config.panel && !docked).then(|| {
            let w = panel::WIDTH.min(canvas.w - 2.0 * theme::GAP);
            let top = canvas.y + theme::HEADER_HEIGHT;
            Rect::new(canvas.right() - w - theme::GAP, top, w, canvas.bottom() - top - theme::GAP)
        });
        self.panel_floats = floating.is_some();
        // A modal takes the mouse from the whole screen; an open list, or else the floating panel, from what is under it.
        self.menu_goes_with_its_button(ui, view);
        let list = self.menu.as_ref().map(|menu| menu.rect);
        // A modal opened by this frame's click must not take that same click for one outside it.
        let modal_was_open = self.modal.is_some();
        ui.blocker = if self.modal.is_some() { Some(view) } else { list.or(floating) };
        // The brand, where a title would be: on macOS the traffic lights sit there.
        if crate::titlebar::CUSTOM {
            let mid = view.y + theme::TITLE_HEIGHT * 0.5 + 1.0;
            p.logo(crate::logo::Logo::App, (view.x + 26.0, mid), 22.0, t.text);
            p.label("AtroxaBot", theme::LABEL, view.x + 42.0, mid - 9.0, t.text_muted);
        }
        self.draw_sidebar(p, ui, sidebar, actions);

        let lifted = Rect::new(canvas.x, canvas.y + 2.0, canvas.w, canvas.h);
        p.shadow_under(lifted, fade(t.shadow, 0.35), theme::CANVAS_RADIUS, 18.0, (canvas, theme::CANVAS_RADIUS, t.bg));
        p.rect(canvas, t.bg, theme::CANVAS_RADIUS);
        let clip = p.push_clip(canvas);
        if self.call.is_some() {
            self.draw_call(p, ui, canvas, actions);
        } else {
            self.draw_chat(p, ui, canvas, actions);
        }
        p.set_clip(clip);
        if side <= 0.0 && floating.is_none() {
            // Opened again, it shows what it shows anew.
            self.limits_shown = None;
        }
        if side > 0.0 {
            let panel = Rect::new(canvas.right() + theme::GAP, canvas.y, panel::WIDTH, canvas.h);
            self.draw_panel(p, ui, panel, actions);
        } else if let Some(floating) = floating {
            ui.blocker = if self.modal.is_some() { Some(view) } else { list };
            self.draw_panel(p, ui, floating, actions);
            // A click outside it puts it away, but not one on the top bar, whose button does that itself.
            let header = Rect::new(canvas.x, canvas.y, canvas.w, theme::HEADER_HEIGHT);
            let outside = !floating.contains(ui.mouse) && !header.contains(ui.mouse);
            if ui.pressed && outside && self.menu.is_none() && self.modal.is_none() && !modal_was_open {
                self.toggle_panel(actions);
            }
        }

        ui.blocker = list;
        if ui.pressed {
            self.modal_by_press = !modal_was_open && self.modal.is_some();
        }
        let released = ui.released;
        ui.released = released && modal_was_open && !self.modal_by_press;
        // What opens over the app is the app's, not the agent's behind it: it wears the theme's own colour, and
        // so does a list it opens.
        if self.modal.is_some() {
            p.theme = own;
        }
        self.draw_modal(p, ui, view, scheme, actions);
        self.follow_choosing(actions);
        ui.released = released;
        ui.blocker = None;
        self.draw_menu(p, ui, actions);
        p.theme = t;
        self.draw_notices(p, ui, canvas);
        // A tooltip lies over everything.
        crate::tip::draw(p, ui, view);
    }

    /// The open modal, over the screen.
    fn draw_modal(&mut self, p: &mut Painter, ui: &mut Ui, view: Rect, scheme: Scheme, actions: &mut Vec<Action>) {
        let Some(mut modal) = self.modal.take() else { return };
        let keep = match &mut modal {
            Modal::Agent(form) => match form.draw(p, ui, view, self, actions) {
                None => true,
                Some(agent_form::Done::Saved(agent)) => {
                    self.save_agent(*agent, actions);
                    false
                }
                Some(agent_form::Done::Deleted(agent)) => {
                    self.delete_agent(&agent, actions);
                    false
                }
                Some(agent_form::Done::Cancelled) => false,
            },
            Modal::Settings(settings) => !settings.draw(p, ui, view, self, scheme, actions),
            Modal::Spotlight(spotlight) => match spotlight.draw(p, ui, view, self) {
                None => true,
                Some(spotlight::Outcome::Close) => false,
                Some(spotlight::Outcome::Run(target)) => {
                    self.run_target(target, actions);
                    false
                }
            },
            Modal::Stats(stats) => !stats.draw(p, ui, view, self),
            Modal::Diff(diff) => !diff.draw(p, ui, view, actions),
            Modal::Picture(look) => !look.draw(p, ui, view),
            Modal::Diagram(chart) => !chart.draw(p, ui, view, actions),
        };
        // Closing it puts away a list it opened; `delete_agent` may have opened another modal.
        if keep {
            self.modal = Some(modal);
        } else {
            self.menu = None;
        }
    }

    /// The session page: a header, the conversation and the composer.
    fn draw_chat(&mut self, p: &mut Painter, ui: &mut Ui, canvas: Rect, actions: &mut Vec<Action>) {
        let t = p.theme;
        let Some(agent) = self.agent_in_use() else {
            self.draw_first_run(p, ui, canvas);
            return;
        };
        let color = Self::color_of(&agent);
        let header = Rect::new(canvas.x, canvas.y, canvas.w, theme::HEADER_HEIGHT);
        let busy = self.thread().is_some_and(|thread| thread.busy);

        // The agent's colour falls faintly from the top of the canvas; in a theme with a light of its own,
        // that light does.
        let light = mix(color, [t.light[0], t.light[1], t.light[2], 1.0], t.light[3]);
        let light = ui.blend(id("canvas-light"), light);
        let strength = match (t.is_light(), self.config.plain_accent) {
            (true, true) => 0.05,
            (true, false) => 0.10,
            (false, _) => 0.08,
        };
        let wash = Rect::new(canvas.x, canvas.y, canvas.w, 300.0_f32.min(canvas.h));
        p.gradient(wash, fade(light, strength), fade(light, 0.0), theme::CANVAS_RADIUS);
        // The composer first: the conversation fills what it leaves. A click
        // in the sidebar this frame may have opened another session.
        self.show_draft();
        // With nothing said yet the message box stands in the middle of the page; with the first message it
        // goes down to its place, where the conversation has it already.
        let empty = self.thread().is_none_or(|thread| thread.loaded && thread.session.entries.is_empty());
        let starts = empty && !self.on_lead() && self.thread().is_none_or(|thread| thread.session.led.is_none());
        let started = ui.spring(id("start-page"), f32::from(u8::from(starts)));
        // Where the window is small, or the message long, it stands as far down as the agent's face needs.
        let face = Self::face_room(&agent);
        let room = canvas.h - theme::HEADER_HEIGHT - face - self.start_box;
        let up = (started * (canvas.h * START_UP).min(room).max(0.0)).round();
        let foot = Rect::new(canvas.x, canvas.y, canvas.w, canvas.h - up);
        let composer_top = self.draw_composer(p, ui, foot, &agent, actions);
        if starts {
            let tall = foot.bottom() - composer_top;
            // It grew by a line: the next frame has it where it stands then.
            ui.animating |= (std::mem::replace(&mut self.start_box, tall) - tall).abs() > 0.5;
            let under = Rect::new(canvas.x, foot.bottom(), canvas.w, up);
            self.draw_recent(p, ui, under, (&agent, started), actions);
        }
        let bottom = if starts { composer_top } else { composer_top + up };
        let area = Rect::new(canvas.x, header.bottom(), canvas.w, bottom - header.bottom());
        let clip = p.push_clip(area);
        if empty && self.on_lead() {
            self.draw_lead_welcome(p, ui, area, &agent, color);
        } else if empty {
            self.draw_welcome(p, ui, area, (&agent, starts), color);
        } else if let Some(session) = self.current.clone()
            && let Some(mut thread) = self.threads.remove(&session)
        {
            // Out of the list while it is drawn: a lead's shows how the other sessions stand.
            let left = thread.desk.left_to_user();
            let worker = |session: &str| self.worker(session, &left);
            let mark = |p: &mut Painter, provider: &Connection, at: (f32, f32), size: f32, ink: Color| {
                self.provider_mark(p, provider, at, size, ink);
            };
            let since = p.here();
            thread.draw(p, ui, area, Around { color, worker: &worker, mark: &mark }, actions);
            // What was in the middle of the page goes with the message box, as the conversation comes.
            p.fade_since(since, 1.0 - started * started);
            self.threads.insert(session.clone(), thread);
            let leaves = (2.0 * started - 1.0).min(1.0);
            if leaves > 0.0 && !self.on_lead() {
                let since = p.here();
                let above = Rect::new(area.x, area.y, area.w, composer_top - area.y);
                self.draw_welcome(p, ui, above, (&agent, true), color);
                p.fade_since(since, leaves);
            }
            let Some(thread) = self.threads.get_mut(&session) else { return };
            // A picture that was clicked opens whole, over the screen.
            if let Some(picture) = thread.clicked_picture.take() {
                self.modal = Some(Modal::Picture(Box::new(picture::Look::new(picture))));
            }
            if let Some(source) = thread.clicked_diagram.take() {
                self.modal = Some(Modal::Diagram(Box::new(chart::Chart::new(source))));
            }
            // A file a turn changed that was clicked opens to what the turn did to it.
            let changed = thread.clicked_change.take().and_then(|(reply, path)| thread.run_change(reply, &path));
            if let Some(file) = changed {
                self.modal = Some(Modal::Diff(Box::new(panel::DiffView::of_turn(&file))));
            }
            let fork = thread.clicked_fork.take();
            let other = thread.clicked_session.take();
            // A pull request's card misses its title or its page: GitHub is asked, from the session's folder.
            for named in thread.wanted_pulls.drain(..) {
                let folder = thread.session.folder().display().to_string();
                actions.push(Action::Git { folder, job: atroxabot_core::git::Job::PullNamed(named) });
            }
            // A link to a file that is not there would otherwise do nothing.
            if let Some(missing) = thread.missing_file.take() {
                let folder = thread.session.folder();
                self.notify(format!("There is no {missing} in {}", folder.display()));
            }
            if let Some(cut) = fork {
                self.fork(cut, actions);
            }
            // A session the lead names, clicked: it opens, where it still is.
            if let Some(other) = other {
                match self.sessions.iter().find(|known| known.id == other).map(|known| known.agent.clone()) {
                    Some(of) if self.agent.as_deref() == Some(of.as_str()) => self.open_session(&other, actions),
                    Some(of) => self.open_found(&of, &other, actions),
                    None => self.notify("That session is not there any more.".into()),
                }
            }
        }
        p.set_clip(clip);
        self.draw_slash(p, ui, actions);
        self.draw_header(p, ui, header, &agent, (color, busy), actions);
    }

    /// The bar over a session: who, the session's title (a click renames
    /// it), and at the right the provider it thinks through, the folder it
    /// works in, the call and the side panel.
    fn draw_header(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        header: Rect,
        agent: &Agent,
        (color, busy): (Color, bool),
        actions: &mut Vec<Action>,
    ) {
        let t = p.theme;
        let mid = header.y + header.h * 0.5;
        let mood = if busy { Mood::Thinking } else { Mood::Idle };
        orb::agent(p, &agent.portrait, (header.x + 30.0, mid), 26.0, color, mood, ui.motion());
        let name_w = p.label(&agent.name, theme::HEADING, header.x + 52.0, mid - 10.0, t.text);

        let mut right = header.right() - 12.0;
        let panel = Rect::new(right - 30.0, mid - 15.0, 30.0, 30.0);
        if self.config.panel {
            p.rect(panel, t.hover, theme::RADIUS_SM);
        }
        if icon_button(p, ui, panel, icon::PANEL, true) {
            self.toggle_panel(actions);
        }
        right = panel.x - 2.0;
        // Only an agent that can be called has a phone: without a voice provider's key it would
        // be a button that only says what is missing.
        if self.can_call() {
            let phone = Rect::new(right - 30.0, mid - 15.0, 30.0, 30.0);
            if icon_button(p, ui, phone, icon::PHONE, true) {
                self.start_call(actions);
            }
            right = phone.x;
        }
        // Who steers the session, where the agent has a lead.
        right = self.draw_steering(p, ui, (right, mid), actions);
        right -= 6.0;

        // Where the session works: a click picks another folder. One in a
        // worktree shows the folder that stands for, on a branch of its own.
        // A lead works in none: its sessions each have their own.
        // On a narrow session the chips' names give way, so the agent's name keeps its place.
        let names = (header.w * 0.16).clamp(60.0, 220.0);
        if !self.on_lead() {
            let folder = self.origin_in_use();
            let label = folder_label(&folder);
            let glyph = if self.wants_worktree() { icon::BRANCH } else { icon::FOLDER };
            let width = 58.0 + p.layout(label, theme::SMALL, None).width().min(names);
            let folder_chip =
                self.toolbar_button(p, ui, (right - width, mid - 15.0), (Some(glyph), label, names), Menu::Folder);
            right = folder_chip.x - 6.0;
        }

        // The provider: a click swaps it.
        let connection = self.connection(agent);
        let name = connection.as_ref().map_or("No provider", |connection| connection.name.as_str());
        let mut label = p.layout(name, theme::SMALL, None);
        label.truncate(p.fonts, names.min(180.0));
        let chip = Rect::new(right - label.width() - 58.0, mid - 15.0, label.width() + 58.0, 30.0);
        let open = self.menu_open(Menu::Provider);
        let hovered = ui.hovered(chip);
        let hover = ui.anim(id("provider-chip"), f32::from(u8::from(hovered || open)));
        p.bordered(
            chip,
            mix(fade(t.surface, 0.0), t.hover, hover),
            15.0,
            1.0,
            mix(t.border_strong, t.border_focus, hover),
        );
        let ink = mix(t.text_muted, t.text, hover);
        match &connection {
            Some(connection) => self.provider_mark(p, connection, (chip.x + 18.0, mid), 15.0, ink),
            None => icon::draw(p, icon::ALERT, (chip.x + 18.0, mid), 14.0, ink),
        }
        p.text(&label, chip.x + 32.0, mid - label.height() * 0.5, ink);
        icon::draw(p, icon::CHEVRON_DOWN, (chip.right() - 15.0, mid), 13.0, fade(ink, 0.7));
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(chip) {
                self.toggle_menu(Menu::Provider, chip);
            }
        }
        right = chip.x - 14.0;

        let left = header.x + 52.0 + name_w + 12.0;
        self.draw_title(p, ui, Rect::new(left, mid - 14.0, right - left, 28.0), actions);
    }

    /// The open session's title, in `area` of the top bar. A click turns it
    /// into a field: Enter or a click elsewhere keeps what was typed, Esc
    /// the old title.
    fn draw_title(&mut self, p: &mut Painter, ui: &mut Ui, area: Rect, actions: &mut Vec<Action>) {
        let t = p.theme;
        if area.w < 80.0 {
            return;
        }
        if let Some(editor) = &mut self.renaming {
            let sound = if editor.heard.is_some() { crate::heard::ROOM } else { 0.0 };
            let typed = editor.lay_out(p, theme::SMALL, None).width() + sound;
            let field = Rect::new(area.x, area.y, (typed + 34.0).clamp(180.0_f32.min(area.w), area.w), area.h);
            p.bordered(field, t.surface, theme::RADIUS_SM, 1.0, t.border_focus);
            let inner = Rect::new(field.x + 9.0, field.y, field.w - 18.0, field.h);
            line_field(p, ui, inner, editor, ("Name this session", theme::SMALL), true);
            if ui.pressed && !ui.hovered(field) {
                self.finish_rename(true, actions);
            }
            return;
        }
        let Some(title) = self.thread().map(|thread| thread.session.title.clone()) else { return };
        let mut text = p.layout(if title.is_empty() { "Untitled" } else { &title }, theme::SMALL, None);
        text.truncate(p.fonts, area.w - 18.0);
        let rect = Rect::new(area.x, area.y, text.width() + 18.0, area.h);
        let hovered = ui.hovered(rect);
        let hover = ui.anim(id("session-title"), f32::from(u8::from(hovered)));
        p.rect(rect, fade(t.hover, hover), theme::RADIUS_SM);
        p.text(&text, rect.x + 9.0, rect.y + (rect.h - text.height()) * 0.5 + 0.5, mix(t.text_faint, t.text, hover));
        if hovered {
            ui.cursor = CursorIcon::Text;
            if ui.clicked(rect) {
                let mut editor = Editor::default();
                editor.insert(&title);
                editor.select_all();
                self.renaming = Some(editor);
                ui.last_edit = ui.time;
            }
        }
    }

    /// The canvas before there is any agent: an invitation to make one.
    fn draw_first_run(&mut self, p: &mut Painter, ui: &mut Ui, canvas: Rect) {
        let t = p.theme;
        let center = canvas.x + canvas.w * 0.5;
        let top = canvas.y + canvas.h * 0.5 - 130.0;
        p.logo(crate::logo::Logo::App, (center, top + 44.0), 150.0, t.text);
        let title = p.layout("Make your first agent", theme::TITLE, None);
        p.text(&title, center - title.width() * 0.5, top + 110.0, t.text);
        let about =
            "Give it a name and say what it is for. You can chat with it, call it, and give it a folder to work in.";
        let about = p.layout(about, theme::BODY, Some(440.0));
        p.text_aligned(&about, center - 220.0, top + 148.0, crate::text::Align::Center, 440.0, t.text_muted);
        let create = Rect::new(center - 80.0, top + 162.0 + about.height(), 160.0, 38.0);
        if button(p, ui, create, "New agent", ButtonStyle::Primary, true) {
            self.modal = Some(Modal::Agent(Box::new(AgentForm::new(None))));
        }
    }

    /// The sessions of `agent` to go on with, under the message box of a new one: the last few, in `area`.
    /// They come and go with the page (`there`, 0 to 1).
    fn draw_recent(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        area: Rect,
        (agent, there): (&Agent, f32),
        actions: &mut Vec<Action>,
    ) {
        let t = p.theme;
        let mut recent: Vec<&SessionSummary> = Vec::with_capacity(RECENT + 1);
        for session in self.sessions.iter().filter(|session| session.agent == agent.id && !session.lead) {
            let at = recent.partition_point(|known| known.updated >= session.updated);
            if at < RECENT {
                recent.insert(at, session);
                recent.truncate(RECENT);
            }
        }
        let width = theme::COLUMN_WIDTH.min(area.w - 48.0);
        let x = area.x + ((area.w - width) * 0.5).round();
        let since = p.here();
        let mut open = None;
        for (at, session) in recent.iter().enumerate() {
            let row = Rect::new(x, area.y + 10.0 + at as f32 * RECENT_H, width, RECENT_H - 2.0);
            if row.bottom() > area.bottom() - 12.0 {
                break;
            }
            let hovered = there > 0.9 && ui.hovered(row);
            let hover = ui.anim(id(("recent", &session.id)), f32::from(u8::from(hovered)));
            p.rect(row, fade(t.hover, hover), theme::RADIUS);
            let mid = row.y + row.h * 0.5;
            icon::draw(p, icon::MESSAGE, (row.x + 23.0, mid), 15.0, t.text_faint);
            let age = p.layout(&ago(unix_now(), session.updated), theme::SMALL, None);
            let mut right = row.right() - 16.0;
            p.text(&age, right - age.width(), mid - age.height() * 0.5, t.text_faint);
            right -= age.width().max(28.0) + 18.0;
            let mut folder = p.layout(folder_label(&session.folder), theme::SMALL, None);
            folder.truncate(p.fonts, width * 0.25);
            p.text(&folder, right - folder.width(), mid - folder.height() * 0.5, t.text_faint);
            right -= folder.width() + 20.0;
            let mut title =
                p.layout(if session.title.is_empty() { "Untitled" } else { &session.title }, theme::BODY, None);
            title.truncate(p.fonts, right - row.x - 44.0);
            let at = (row.x + 44.0, mid - title.height() * 0.5);
            let ink = mix(t.text_muted, t.text, 0.4 + 0.6 * hover);
            // The name of another session is shown to who points at it.
            if self.config.streamer && !hovered {
                veiled(p, &title, at, ink);
            } else {
                p.text(&title, at.0, at.1, ink);
            }
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    open = Some(session.id.clone());
                }
            }
        }
        p.fade_since(since, there * there);
        if let Some(session) = open {
            self.open_session(&session, actions);
        }
    }

    /// How much room the face of `agent`, its name and what it is for take over the message box that a session
    /// begins with.
    fn face_room(agent: &Agent) -> f32 {
        if agent.tagline.trim().is_empty() { 184.0 } else { 214.0 }
    }

    /// The canvas of a session nobody has written in yet: the agent's face, right over the message box where
    /// that stands in the middle of the page (`starts`); else, for one a lead made, how it works as well.
    fn draw_welcome(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        area: Rect,
        (agent, starts): (&Agent, bool),
        color: Color,
    ) {
        let t = p.theme;
        let center = area.x + area.w * 0.5;
        let room = Self::face_room(agent);
        let since = p.here();
        let top = if starts { area.bottom() - room + 6.0 } else { area.y + (area.h * 0.5 - 150.0).max(24.0) };
        let appear = ui.arrive(id(("welcome", &agent.id)));
        let face = (center, top + 48.0 - 10.0 * (1.0 - appear));
        // Its light falls on the page.
        let halo = Rect::new(center - 60.0, face.1 - 40.0, 120.0, 90.0);
        let clip = p.clip();
        p.set_clip(Rect::new(area.x, area.y - theme::HEADER_HEIGHT, area.w, area.h + theme::HEADER_HEIGHT));
        p.shadow(halo, fade(color, appear * if t.is_light() { 0.28 } else { 0.16 }), 45.0, 110.0);
        p.set_clip(clip);
        orb::agent(p, &agent.portrait, face, 84.0, color, Mood::Idle, ui.motion());
        // A session its lead made that has not begun: what it is about, and what it will be told.
        let first = self.thread().map(|thread| &thread.session);
        let first = first.and_then(|session| session.led.as_ref().map(|led| (&session.title, led.waiting.trim())));
        let first = first.filter(|(_, brief)| !brief.is_empty());
        let mut name = p.layout(first.map_or(agent.name.as_str(), |(title, _)| title), theme::TITLE, None);
        name.truncate(p.fonts, area.w - 64.0);
        p.text(&name, center - name.width() * 0.5, top + 112.0, fade(t.text, appear));
        let mut y = top + 112.0 + name.height() + 6.0;
        let brief = first.map(|(_, brief)| match brief.char_indices().nth(BRIEF_SHOWN) {
            Some((end, _)) => format!("{}…", brief[..end].trim_end()),
            None => brief.to_owned(),
        });
        let tagline = brief.as_deref().unwrap_or(agent.tagline.trim());
        if !tagline.is_empty() {
            let tagline = p.layout(tagline, theme::BODY, Some((area.w - 64.0).min(520.0)));
            p.text_aligned(&tagline, center - 260.0, y, crate::text::Align::Center, 520.0, fade(t.text_muted, appear));
            y += tagline.height() + 6.0;
        }
        if starts {
            // Where there is no room for it, it is not there, rather than cut.
            p.fade_since(since, ((area.h - room) / 40.0 + 1.0).clamp(0.0, 1.0));
            return;
        }
        // Three facts worth knowing before the first message.
        let connection = self.connection(agent);
        let thinks = connection.as_ref().map_or_else(
            || "No provider".to_owned(),
            |connection| format!("{} · {}", connection.name, self.model_in_use(connection, &agent.model).label),
        );
        let folder = self.origin_in_use();
        let folder = if folder.is_empty() { "Your home folder".to_owned() } else { folder };
        let folder = if self.wants_worktree() { format!("{folder}, in a worktree of its own") } else { folder };
        let facts =
            [(icon::SPARKLES, thinks), (icon::FOLDER, folder), (icon::SHIELD, agent.autonomy.label().to_owned())];
        y += 18.0;
        for (glyph, fact) in facts {
            let mut line = p.layout(&fact, theme::SMALL, None);
            line.truncate(p.fonts, (area.w - 120.0).min(520.0));
            let x = center - f32::midpoint(line.width(), 24.0);
            // What it thinks through wears that provider's mark.
            match connection.as_ref().filter(|_| glyph == icon::SPARKLES) {
                Some(connection) => {
                    self.provider_mark(p, connection, (x + 7.0, y + 9.0), 14.0, fade(t.text_faint, appear));
                }
                None => icon::draw(p, glyph, (x + 7.0, y + 9.0), 14.0, fade(t.text_faint, appear)),
            }
            p.text(&line, x + 24.0, y, fade(t.text_faint, appear));
            y += 26.0;
        }
    }

    /// Problems, stacked under the header until dismissed.
    fn draw_notices(&mut self, p: &mut Painter, ui: &mut Ui, canvas: Rect) {
        let t = p.theme;
        let width = 460.0_f32.min(canvas.w - 32.0);
        let x = canvas.x + ((canvas.w - width) * 0.5).round();
        let mut y = canvas.y + theme::HEADER_HEIGHT + 8.0;
        let mut close = None;
        for (index, notice) in self.notices.iter().enumerate() {
            let text = p.layout(notice, theme::SMALL, Some(width - 60.0));
            let card = Rect::new(x, y, width, text.height() + 24.0);
            p.shadow(Rect::new(card.x, card.y + 4.0, card.w, card.h), t.shadow, theme::RADIUS, 14.0);
            p.bordered(card, t.surface, theme::RADIUS, 1.0, fade(t.danger, 0.5));
            icon::draw(p, icon::ALERT, (card.x + 18.0, card.y + 21.0), 15.0, t.danger);
            p.text(&text, card.x + 34.0, card.y + 12.0, t.text);
            if icon_button(p, ui, Rect::new(card.right() - 32.0, card.y + 7.0, 26.0, 26.0), icon::X, true) {
                close = Some(index);
            }
            y = card.bottom() + 8.0;
        }
        if let Some(index) = close {
            self.notices.remove(index);
        }
    }

    /// A key was pressed.
    pub fn key(
        &mut self,
        event: &KeyEvent,
        mods: ModifiersState,
        clipboard: &mut Option<Clipboard>,
        actions: &mut Vec<Action>,
    ) {
        let primary = if cfg!(target_os = "macos") { mods.super_key() } else { mods.control_key() };
        // Before everything else: it has to work whatever is open.
        if primary
            && mods.shift_key()
            && !mods.alt_key()
            && matches!(&event.logical_key, Key::Character(c) if c.eq_ignore_ascii_case("h"))
        {
            if event.state.is_pressed() && !event.repeat {
                self.toggle_streamer(actions);
            }
            return;
        }
        // The user's dictation keys, where this window is the one that hears them.
        if let PhysicalKey::Code(code) = event.physical_key
            && self.own_speech_key((code, event.state.is_pressed(), event.repeat), mods, Instant::now(), actions)
        {
            return;
        }
        // Esc forgets a dictation into another program here too, whatever is open: where no key of another
        // program is watched, this window is the only one that hears it.
        if event.state.is_pressed()
            && matches!(event.logical_key, Key::Named(NamedKey::Escape))
            && self.escape_forgets(actions)
        {
            return;
        }
        // A row of the sidebar that is carried goes back to where it was.
        if event.state.is_pressed() && matches!(event.logical_key, Key::Named(NamedKey::Escape)) && self.drop_drag() {
            return;
        }
        self.show_draft();
        // While the user speaks to a text box of the app, Enter and Esc are about that, whatever is open.
        let (escape, enter) = (
            matches!(event.logical_key, Key::Named(NamedKey::Escape)),
            matches!(event.logical_key, Key::Named(NamedKey::Enter)),
        );
        if event.state.is_pressed()
            && !self.speaking_to_the_box()
            && self.speaking_key(enter && !mods.shift_key(), escape, actions)
        {
            return;
        }
        if self.menu.is_some() {
            self.menu_key(event, mods, clipboard, actions);
            return;
        }
        if let Some(mut modal) = self.modal.take() {
            let mut run = None;
            let close = match &mut modal {
                Modal::Agent(form) => form.key(event, mods, clipboard),
                Modal::Settings(settings) => settings.key(event, mods, clipboard),
                Modal::Spotlight(spotlight) => match spotlight.key(event, mods, clipboard, self, actions) {
                    None => false,
                    Some(spotlight::Outcome::Close) => true,
                    Some(spotlight::Outcome::Run(target)) => {
                        run = Some(target);
                        true
                    }
                },
                Modal::Diagram(chart) => {
                    if event.state.is_pressed() {
                        chart.key(event, mods);
                    }
                    escape
                }
                Modal::Stats(stats) => {
                    if let Some((down, whole)) = paging(&event.logical_key, primary) {
                        stats.page(down, whole);
                    }
                    escape
                }
                Modal::Diff(diff) => {
                    if let Some((down, whole)) = paging(&event.logical_key, primary) {
                        diff.page(down, whole);
                    }
                    escape
                }
                Modal::Picture(look) => {
                    if event.state.is_pressed() {
                        look.key(event, mods);
                    }
                    escape
                }
            };
            if !close {
                self.modal = Some(modal);
            }
            if let Some(target) = run {
                self.run_target(target, actions);
            }
            return;
        }
        // While the user speaks to the message box, Enter and Esc are about that.
        if event.state.is_pressed() && self.speaking_key(enter && !mods.shift_key(), escape, actions) {
            return;
        }
        // Shortcuts of the screen itself.
        if let Some(back) = travel_key(&event.logical_key, mods) {
            self.travel(back, actions);
            return;
        }
        if primary && let Key::Character(c) = &event.logical_key {
            match c.as_str() {
                "," => {
                    self.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::General))));
                    return;
                }
                "k" | "K" => {
                    self.modal = Some(Modal::Spotlight(Box::default()));
                    return;
                }
                "n" | "N" if mods.shift_key() => {
                    self.modal = Some(Modal::Agent(Box::new(AgentForm::new(None))));
                    return;
                }
                "n" | "N" => {
                    self.new_session();
                    return;
                }
                "f" | "F" if self.renaming.is_none() => {
                    self.find();
                    return;
                }
                _ => {}
            }
        }
        if let Some((down, whole)) = paging(&event.logical_key, primary) {
            // Whatever has the keyboard, these keys are the conversation's: no line being typed uses them.
            if let Some(thread) = self.thread_mut() {
                thread.page(down, whole);
            }
        } else if let Some(editor) = &mut self.renaming {
            // The session's title, being changed in the top bar.
            if escape || enter {
                self.finish_rename(enter, actions);
            } else {
                edit_key(editor, event, mods, clipboard);
            }
        } else if self.find_key(event, mods, clipboard) {
            // The bar that finds text in the conversation had the keyboard, or Esc put it away.
        } else if escape && self.panel_floats && self.config.panel {
            // The side panel floating over the session goes first.
            self.toggle_panel(actions);
        } else if self.call.is_some() {
            if escape {
                self.end_call(actions);
            } else if matches!(&event.logical_key, Key::Character(c) if c.eq_ignore_ascii_case("m")) {
                self.toggle_mute(actions);
            }
        } else {
            self.chat_key(event, mods, clipboard, actions);
        }
    }

    /// Whether the bar that finds text in the open conversation has the keyboard.
    pub(super) fn finding(&self) -> bool {
        self.call.is_none() && self.thread().and_then(|thread| thread.find.as_ref()).is_some_and(|find| find.focused)
    }

    /// Ctrl+F: opens that bar over the open conversation, or gives it the
    /// keyboard again. What is marked in the conversation (a line of it at
    /// most) is what it looks for first.
    fn find(&mut self) {
        if self.call.is_some() {
            return;
        }
        let Some(thread) = self.thread_mut().filter(|thread| thread.loaded && !thread.session.entries.is_empty())
        else {
            return;
        };
        let marked = thread.selected_text().filter(|marked| !marked.contains('\n') && marked.chars().count() <= 80);
        match (&mut thread.find, marked) {
            (Some(find), None) => {
                find.focused = true;
                find.editor.select_all();
            }
            (_, marked) => thread.open_find(&marked.unwrap_or_default(), true, false),
        }
    }

    /// A key while that bar is open: its own while it has the keyboard,
    /// and Esc puts it away either way. Returns whether the key was taken.
    fn find_key(&mut self, event: &KeyEvent, mods: ModifiersState, clipboard: &mut Option<Clipboard>) -> bool {
        if self.call.is_some() {
            return false;
        }
        let escape = matches!(event.logical_key, Key::Named(NamedKey::Escape));
        let Some(thread) = self.thread_mut() else { return false };
        let Some(find) = &mut thread.find else { return false };
        if find.focused {
            if find.key(event, mods, clipboard) == find::Typed::Closed {
                thread.find = None;
            }
            true
        } else if escape {
            thread.find = None;
            true
        } else {
            false
        }
    }

    /// A key on the session page: approvals first, then the composer.
    fn chat_key(
        &mut self,
        event: &KeyEvent,
        mods: ModifiersState,
        clipboard: &mut Option<Clipboard>,
        actions: &mut Vec<Action>,
    ) {
        // A question of the agent's takes the keys until it is answered.
        if let Some((session, ask)) = self.facing_ask()
            && self.asks_question(&session, &ask)
        {
            let verdict = self.question.as_mut().and_then(|form| form.key(event, mods, clipboard, &ask.input));
            if let Some(verdict) = verdict {
                self.question = None;
                self.decide(verdict, actions);
            }
            return;
        }
        let asking = self.facing_ask().is_some();
        // The lead asks for a yes or no: Enter with nothing typed says yes, as for an approval.
        let wants = !asking && self.facing_lead();
        let empty = self.composer.editor.text().is_empty();
        let primary = if cfg!(target_os = "macos") { mods.super_key() } else { mods.control_key() };
        let nothing_marked = self.composer.editor.selection().is_empty();
        if self.slash_key(event) || self.mention_key(event) {
            // A folder that was taken lists what is in it.
            self.mention_typed(actions);
            return;
        }
        let guessed = self.suggestion_shown().is_some();
        match &event.logical_key {
            // The message box shows what the agent guesses comes next: Tab writes it in, Esc puts it away.
            Key::Named(NamedKey::Tab) if guessed && !mods.shift_key() => self.take_suggestion(),
            Key::Named(NamedKey::Escape) if guessed && !asking => self.drop_suggestion(),
            // A paste with no text on the clipboard brings what else is there: files, or a picture.
            Key::Character(c) if primary && c.eq_ignore_ascii_case("v") => {
                if clipboard.is_none() {
                    *clipboard = Clipboard::new().ok();
                }
                let words = clipboard.as_mut().and_then(|clipboard| clipboard.get_text().ok());
                if words.is_none_or(|words| words.is_empty()) {
                    actions.push(Action::PasteFiles);
                } else {
                    self.composer.key(event, mods, clipboard);
                }
            }
            // Copy takes what is selected in the conversation, unless something is marked in the draft.
            Key::Character(c) if primary && c.eq_ignore_ascii_case("c") && nothing_marked => {
                if let Some(text) = self.thread().and_then(Thread::selected_text) {
                    actions.push(Action::Copy(text));
                }
            }
            // In an empty message box the up arrow brings back what still waits to be read, and else the
            // arrows go through what was sent before, as in a terminal.
            Key::Named(NamedKey::ArrowUp)
                if !primary && !mods.shift_key() && !mods.alt_key() && self.recall_waiting(actions) => {}
            Key::Named(key @ (NamedKey::ArrowUp | NamedKey::ArrowDown))
                if !primary && !mods.shift_key() && !mods.alt_key() && self.recall(*key == NamedKey::ArrowUp) => {}
            // With nothing typed, Enter and Esc answer a waiting approval.
            Key::Named(NamedKey::Enter) if asking && empty => self.decide(Verdict::Allow, actions),
            Key::Named(NamedKey::Escape) if asking => self.deny(actions),
            Key::Named(NamedKey::Enter) if wants && empty => self.answer_lead(true, false, actions),
            Key::Named(NamedKey::Escape) if wants && self.thread().is_some_and(|thread| !thread.busy) => {
                self.answer_lead(false, false, actions);
            }
            Key::Named(NamedKey::Escape) => self.stop(actions),
            // While the agent works, Enter puts the message in line for its next step,
            // and Ctrl/Cmd+Enter has it read at once.
            Key::Named(NamedKey::Enter) if !mods.shift_key() => {
                let busy = self.thread().is_some_and(|thread| thread.busy);
                let (text, files) = self.take_draft();
                self.send(&text, false, files, actions);
                if busy
                    && primary
                    && let Some(session) = self.current.clone()
                {
                    self.hurry(&session, actions);
                }
            }
            _ => self.composer.key(event, mods, clipboard),
        }
        self.mention_typed(actions);
    }

    /// Text committed by an input method.
    pub fn ime_commit(&mut self, text: &str, actions: &mut Vec<Action>) {
        self.show_draft();
        let (answering, finding) = (self.answering(), self.finding());
        match &mut self.modal {
            Some(Modal::Agent(form)) => form.commit(text),
            Some(Modal::Settings(settings)) => settings.commit(text),
            Some(Modal::Spotlight(spotlight)) => spotlight.insert(text, actions),
            Some(Modal::Stats(_) | Modal::Diff(_) | Modal::Picture(_) | Modal::Diagram(_)) => {}
            None => match &mut self.renaming {
                Some(editor) => editor.insert(text),
                None if answering => {
                    if let Some(form) = &mut self.question {
                        form.insert(text);
                    }
                }
                None if finding => {
                    if let Some(find) = self.thread_mut().and_then(|thread| thread.find.as_mut()) {
                        find.editor.insert(text);
                    }
                }
                None => self.composer.commit(text),
            },
        }
        self.mention_typed(actions);
    }

    /// Text an input method is composing, with its cursor.
    pub fn ime_preedit(&mut self, text: String, cursor: Option<(usize, usize)>) {
        if self.modal.is_none() && self.renaming.is_none() && !self.finding() && !self.answering() {
            self.composer.preedit = if text.is_empty() { None } else { Some((text, cursor)) };
        }
    }

    /// Where the caret is, for the input method's window.
    pub fn ime_area(&self) -> Option<Rect> {
        match &self.modal {
            Some(Modal::Agent(form)) => form.caret(),
            Some(Modal::Settings(settings)) => settings.caret(),
            Some(_) => None,
            None => self.composer.caret,
        }
    }

    /// Something happened on the call.
    pub fn call_event(&mut self, event: CallEvent, actions: &mut Vec<Action>) {
        let Some(call) = &mut self.call else { return };
        match event {
            CallEvent::State(state) => call.state = state,
            CallEvent::Level { input, output } => (call.input, call.output) = (input, output),
            CallEvent::Utterance(text) => {
                // What this computer heard is written the user's way: their own words, no hesitations.
                let how = &self.config.speech;
                let written = if call.here { atroxabot_core::speech::finish(&text, how) } else { String::new() };
                let text = if written.is_empty() { text } else { written };
                call.heard.clone_from(&text);
                self.send(&text, true, Vec::new(), actions);
            }
            CallEvent::BargeIn => self.barge_in(actions),
            CallEvent::Problem(text) => self.notify(text),
            CallEvent::Ended(reason) => {
                self.end_call(actions);
                self.notify(format!("The call ended: {reason}"));
            }
        }
    }
}

/// Whether a key goes back (`true`) or forward through the sessions looked at, as the mouse's side
/// buttons do: Alt with the left or right arrow, and on macOS, where those go through a line's
/// words, Cmd with `[` or `]`. `None` for any other key.
fn travel_key(key: &Key, mods: ModifiersState) -> Option<bool> {
    travel_key_on(key, mods, cfg!(target_os = "macos"))
}

/// [`travel_key`] on macOS (`mac`) or elsewhere.
fn travel_key_on(key: &Key, mods: ModifiersState, mac: bool) -> Option<bool> {
    let only = |wanted: ModifiersState| mods == wanted;
    match key {
        Key::Named(NamedKey::ArrowLeft) if !mac && only(ModifiersState::ALT) => Some(true),
        Key::Named(NamedKey::ArrowRight) if !mac && only(ModifiersState::ALT) => Some(false),
        Key::Character(c) if mac && only(ModifiersState::SUPER) && c == "[" => Some(true),
        Key::Character(c) if mac && only(ModifiersState::SUPER) && c == "]" => Some(false),
        _ => None,
    }
}

/// What a key asks of whatever scrolls: Page Up and Page Down a page up or down (`false`, `true`),
/// and with Ctrl/Cmd (`primary`) Home and End its start or its end, which the second value says.
/// Alone, Home and End are the line's that is being typed. `None` for any other key.
fn paging(key: &Key, primary: bool) -> Option<(bool, bool)> {
    match key {
        Key::Named(NamedKey::PageUp) => Some((false, false)),
        Key::Named(NamedKey::PageDown) => Some((true, false)),
        Key::Named(NamedKey::Home) if primary => Some((false, true)),
        Key::Named(NamedKey::End) if primary => Some((true, true)),
        _ => None,
    }
}

/// The provider the turn of `thread` runs on, for the usage log: the one
/// its message went to, whatever the session or its agent was given since.
fn ran_on(thread: &Thread, agents: &[Agent]) -> String {
    let own = || agents.iter().find(|agent| agent.id == thread.session.agent).map(|agent| &agent.connection);
    let known = [&thread.sent_on, &thread.session.provider].into_iter().find(|provider| !provider.is_empty());
    known.or_else(own).cloned().unwrap_or_default()
}

/// What an approval or a question is about, and which of the two it is.
fn asked_for(ask: &atroxabot_core::Ask) -> (Kind, String) {
    if ask.tool == question::TOOL {
        let asked = if ask.summary.is_empty() { question::first(&ask.input) } else { ask.summary.clone() };
        return (Kind::Question, asked);
    }
    // A server's own words say what it asks for; a tool call is said by its name and what it is about.
    let about = match (ask.from.is_empty(), ask.summary.is_empty()) {
        (false, _) if !ask.reason.is_empty() => format!("{}: {}", ask.from, ask.reason),
        (false, _) => format!("{} asks for your go-ahead.", ask.from),
        (true, false) => format!("{}: {}", ask.tool, ask.summary),
        (true, true) => format!("It wants to use {}.", ask.tool),
    };
    (Kind::Approval, about)
}

/// The last words of the newest reply: what a notification says an agent finished with.
fn last_words(session: &Session) -> &str {
    let Some(atroxabot_core::Entry::Reply(reply)) = session.entries.last() else { return "" };
    reply
        .blocks
        .iter()
        .rev()
        .find_map(|block| match block {
            atroxabot_core::Block::Text { text } if !text.trim().is_empty() => Some(text.as_str()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The record of a response that is no reply of `session`'s own (a subagent's, a guess at the next
/// message): what `model` used for it, counted today. None when it used nothing.
fn used_apart(session: &Session, model: &str, usage: atroxabot_core::Usage, cost: f64) -> Option<Record> {
    let reply = atroxabot_core::Reply {
        model: model.to_owned(),
        usage,
        cost,
        at: unix_now(),
        ..atroxabot_core::Reply::default()
    };
    let spent = Session {
        id: session.id.clone(),
        agent: session.agent.clone(),
        entries: vec![atroxabot_core::Entry::from(reply)],
        ..Session::default()
    };
    Ledger::collect(std::slice::from_ref(&spent)).records.pop().filter(|record| record.input + record.output > 0)
}

/// What logs `record` of what the turn of `thread` used: under the provider it runs on, with that
/// provider's name and mark, which the log keeps for when the provider is gone.
fn log_usage(mut record: Record, thread: &Thread, agents: &[Agent], config: &Config) -> Action {
    record.provider = ran_on(thread, agents);
    if let Some(connection) = config.connection(&record.provider) {
        record.provider_mark = menu::icon_key(&connection);
        record.provider_name = connection.name;
    }
    Action::LogUsage(Box::new(record))
}

/// Takes what a turn just reported of an account's limits into what is
/// `known` of them. A turn only reports the windows its model counts
/// against (the weekly one for Fable only on a Fable turn), so a window
/// not named this time keeps what it last said.
fn merge_limits(known: &mut Limits, new: Limits) {
    (known.at, known.status, known.resets, known.kind) = (new.at, new.status, new.resets, new.kind);
    for mut window in new.windows {
        match known.windows.iter_mut().find(|old| old.name == window.name) {
            Some(old) => {
                // A reply does not say which model a week of its own is for; a check did.
                if window.label.is_empty() {
                    window.label = std::mem::take(&mut old.label);
                }
                *old = window;
            }
            None => known.windows.push(window),
        }
    }
    order_windows(&mut known.windows);
}

/// Puts a plan's windows in the order they are shown: the short window
/// first, then the week, then those of some models only, a group's together and the short one first
/// (Antigravity has both for each of its groups, its own models' first).
fn order_windows(windows: &mut [LimitWindow]) {
    windows.sort_by_cached_key(|window| {
        let name = window.name.as_str();
        let models = ["five_hour_", "seven_day_"].iter().find_map(|length| name.strip_prefix(length)).unwrap_or(name);
        (name != "five_hour", name != "seven_day", models != "gemini", models.to_owned(), name.to_owned())
    });
}

/// When `then` is, seen from `now`: "now", "in 12m", "in 3h 12m", "in 2d 4h".
fn until(now: u64, then: u64) -> String {
    let minutes = then.saturating_sub(now) / 60;
    match minutes {
        0 => "now".to_owned(),
        1..60 => format!("in {minutes}m"),
        60..1440 => format!("in {}h {}m", minutes / 60, minutes % 60),
        _ => format!("in {}d {}h", minutes / 1440, minutes % 1440 / 60),
    }
}

/// An amount in USD: "$0.42", or "$128" from a hundred on.
fn money(usd: f64) -> String {
    if usd >= 100.0 { format!("${usd:.0}") } else { format!("${usd:.2}") }
}

/// "now", "5m", "3h", "2d" or "4w": how long ago `then` was.
fn ago(now: u64, then: u64) -> String {
    let seconds = now.saturating_sub(then);
    match seconds {
        0..60 => "now".to_owned(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        86_400..604_800 => format!("{}d", seconds / 86_400),
        _ => format!("{}w", seconds / 604_800),
    }
}

/// A folder as a chip shows it: its name, or "Home" for none and for the user's own, whose name is theirs.
fn folder_label(folder: &str) -> &str {
    let home = || std::env::home_dir().is_some_and(|home| home == std::path::Path::new(folder));
    if folder.is_empty() || home() { "Home" } else { folder_name(folder) }
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{Entry, Usage};

    use super::*;

    #[test]
    fn times_and_usage_read_well() {
        let times = (ago(100, 100), ago(100, 30), ago(7300, 100), ago(200_000, 0));
        assert_eq!(times, ("now".into(), "1m".into(), "2h".into(), "2d".into()));
        assert_eq!(ago(0, 100), "now", "a clock that went back");
        assert_eq!((money(0.4249), money(128.4)), ("$0.42".into(), "$128".into()));
        // A turn on another model adds its window; the others keep what they last said.
        let window = |name: &str, used: f64| atroxabot_core::LimitWindow {
            name: name.into(),
            used,
            resets: 9,
            label: String::new(),
        };
        let mut known = Limits::default();
        let fable =
            vec![window("seven_day_overage_included", 0.42), window("seven_day", 0.61), window("five_hour", 0.28)];
        merge_limits(
            &mut known,
            Limits { at: 1, status: "allowed".into(), resets: 9, kind: String::new(), windows: fable },
        );
        merge_limits(
            &mut known,
            Limits {
                at: 2,
                status: "allowed_warning".into(),
                resets: 9,
                kind: String::new(),
                windows: vec![window("five_hour", 0.3)],
            },
        );
        let shown: Vec<(&str, f64)> = known.windows.iter().map(|w| (w.name.as_str(), w.used)).collect();
        assert_eq!(shown, [("five_hour", 0.3), ("seven_day", 0.61), ("seven_day_overage_included", 0.42)]);
        assert_eq!((known.status.as_str(), known.at), ("allowed_warning", 2));
        // Antigravity's groups of models stay together, its own first.
        let mut groups =
            ["seven_day_claude_and_gpt", "seven_day_gemini", "five_hour_claude_and_gpt", "five_hour_gemini"]
                .map(|name| window(name, 0.1));
        order_windows(&mut groups);
        let order = groups.each_ref().map(|window| window.name.as_str());
        assert_eq!(
            order,
            ["five_hour_gemini", "seven_day_gemini", "five_hour_claude_and_gpt", "seven_day_claude_and_gpt"]
        );
        let times = [until(100, 90), until(0, 720), until(0, 11_520), until(0, 187_200)];
        assert_eq!(times, ["now", "in 12m", "in 3h 12m", "in 2d 4h"]);
        assert_eq!((folder_label(""), folder_label("C:\\code\\parser")), ("Home", "parser"));
    }

    pub(super) fn signed_in(shell: &mut Shell) {
        let mut info = ClaudeInfo::default();
        info.account.email = "me@example.com".into();
        shell.claude_info(Connection::CLAUDE_AGENT, Ok(info));
    }

    #[test]
    fn a_turn_runs_from_prompt_to_saved_reply() {
        let agent = Agent::new("Scout");
        let mut shell = Shell::new(Config::default(), vec![agent.clone()], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::ProbeClaude(_))), "Claude Code is asked what it offers");
        signed_in(&mut shell);
        shell.set_folder("/work", &mut actions);
        shell.send("Find the bug", false, Vec::new(), &mut actions);
        let session = shell.current.clone().expect("a session was started");
        let sent = |a: &Action, expected: &str| matches!(a, Action::Send { text, session, .. } if text == expected && session.workdir == "/work");
        assert!(actions.iter().any(|a| sent(a, "Find the bug")), "the session works in the chosen folder");
        assert!(shell.is_busy() && shell.sessions[0].title == "Find the bug");
        assert_eq!(shell.config.recent_folders, ["/work"]);

        // A second message while busy waits for the turn to end.
        shell.send("and the other one", false, Vec::new(), &mut actions);
        actions.clear();
        shell.agent_event(&session, AgentEvent::Text("Found it.".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(actions.iter().any(|a| sent(a, "and the other one")));
        assert_eq!(shell.sessions.len(), 1);

        shell.agent_event(&session, AgentEvent::TurnEnded { problem: Some("It broke.".into()) }, &mut actions);
        assert!(!shell.is_busy());
        shell.delete_agent(&agent.id, &mut actions);
        assert!(shell.sessions.is_empty() && matches!(shell.modal, Some(Modal::Agent(_))), "nobody left: make someone");
    }

    #[test]
    fn the_mouse_goes_back_and_forward_through_the_sessions_looked_at() {
        let (scout, other) = (Agent::new("Scout"), Agent::new("Other"));
        let summary = |id: &str, agent: &Agent, updated| SessionSummary {
            id: id.into(),
            agent: agent.id.clone(),
            updated,
            ..SessionSummary::default()
        };
        let saved = vec![summary("b", &scout, 20), summary("a", &scout, 10), summary("x", &other, 5)];
        let mut shell = Shell::new(Config::default(), vec![scout.clone(), other.clone()], saved);
        let mut actions = Vec::new();
        signed_in(&mut shell);
        shell.start(&mut actions);
        // What a frame does: the history is told where the user is.
        let at = |shell: &Shell| (shell.agent.clone().unwrap_or_default(), shell.current.clone().unwrap_or_default());
        shell.mark_place();
        assert_eq!(at(&shell), (scout.id.clone(), "b".to_owned()));
        shell.travel(true, &mut actions);
        assert_eq!(at(&shell).1, "b", "nowhere to go back to yet");

        shell.open_session("a", &mut actions);
        shell.mark_place();
        shell.select_agent(&other.id, &mut actions);
        shell.mark_place();
        assert_eq!(at(&shell), (other.id.clone(), "x".to_owned()));
        // Back across agents, then on to the session before that, and forward again.
        shell.travel(true, &mut actions);
        assert_eq!(at(&shell), (scout.id.clone(), "a".to_owned()));
        shell.mark_place();
        shell.travel(true, &mut actions);
        assert_eq!(at(&shell).1, "b");
        shell.travel(false, &mut actions);
        shell.travel(false, &mut actions);
        assert_eq!(at(&shell), (other.id.clone(), "x".to_owned()));
        shell.travel(false, &mut actions);
        assert_eq!(at(&shell).1, "x", "nothing lies ahead");

        // A session that was deleted is passed over.
        shell.delete_session("a", false, &mut actions);
        shell.travel(true, &mut actions);
        assert_eq!(at(&shell), (scout.id.clone(), "b".to_owned()));

        // With a window or a menu over the page, back puts that away and goes nowhere; forward does nothing.
        shell.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::General))));
        shell.travel(false, &mut actions);
        assert!(shell.modal.is_some());
        shell.travel(true, &mut actions);
        assert!(shell.modal.is_none() && at(&shell).1 == "b");

        // A subagent open in the conversation's place is left with back, and found again with forward.
        let mut session = Session { id: "b".into(), agent: scout.id.clone(), ..Session::default() };
        session.prompt("look around", "");
        let call = atroxabot_core::ToolUse { id: "call-1".into(), name: "Agent".into(), ..Default::default() };
        session.apply(&AgentEvent::ToolCall(call));
        shell.threads.insert("b".into(), Thread::new(session));
        shell.mark_place();
        shell.threads.get_mut("b").unwrap().open_agent(Some("call-1".into()));
        shell.mark_place();
        shell.travel(true, &mut actions);
        assert_eq!(shell.threads["b"].sub, None);
        shell.travel(false, &mut actions);
        assert_eq!(shell.threads["b"].sub.as_deref(), Some("call-1"));
        // The conversation was cleared: forward to the subagent that is gone opens the conversation, and
        // the history takes that as where the user is. Nothing is behind it but the conversation itself, so
        // back and forward stay there instead of going to and fro between it and what is gone.
        shell.travel(true, &mut actions);
        shell.threads.get_mut("b").unwrap().session.entries.clear();
        shell.travel(false, &mut actions);
        assert_eq!(shell.threads["b"].sub, None);
        for back in [true, false, true] {
            shell.mark_place();
            shell.travel(back, &mut actions);
            assert_eq!((at(&shell).1.as_str(), &shell.threads["b"].sub), ("b", &None));
        }
    }

    #[test]
    fn the_keys_that_go_back_and_forward_leave_typing_alone() {
        let (left, right) = (Key::Named(NamedKey::ArrowLeft), Key::Named(NamedKey::ArrowRight));
        let (open, close) = (Key::Character("[".into()), Key::Character("]".into()));
        let (alt, cmd) = (ModifiersState::ALT, ModifiersState::SUPER);
        assert_eq!((travel_key_on(&left, alt, false), travel_key_on(&right, alt, false)), (Some(true), Some(false)));
        assert_eq!((travel_key_on(&open, cmd, true), travel_key_on(&close, cmd, true)), (Some(true), Some(false)));
        // On macOS, Alt with an arrow goes through a line's words.
        assert_eq!((travel_key_on(&left, alt, true), travel_key_on(&open, cmd, false)), (None, None));
        // An arrow alone, or with more held, is the typed line's.
        assert_eq!(travel_key_on(&left, ModifiersState::empty(), false), None);
        assert_eq!(travel_key_on(&left, alt | ModifiersState::SHIFT, false), None);
        assert_eq!(travel_key_on(&left, ModifiersState::CONTROL, false), None);
    }

    #[test]
    fn page_keys_are_told_from_the_keys_of_a_typed_line() {
        let (up, down) = (Key::Named(NamedKey::PageUp), Key::Named(NamedKey::PageDown));
        let (home, end) = (Key::Named(NamedKey::Home), Key::Named(NamedKey::End));
        assert_eq!((paging(&up, false), paging(&down, true)), (Some((false, false)), Some((true, false))));
        assert_eq!((paging(&home, true), paging(&end, true)), (Some((false, true)), Some((true, true))));
        assert_eq!((paging(&home, false), paging(&end, false)), (None, None), "alone they are the typed line's");
        assert_eq!(paging(&Key::Named(NamedKey::ArrowDown), true), None);
    }

    #[test]
    fn notes_go_with_the_last_session_of_a_project_and_with_the_agent() {
        let (scout, other) = (Agent::new("Scout"), Agent::new("Other"));
        let summary = |id: &str, agent: &Agent, folder: &str| SessionSummary {
            id: id.into(),
            agent: agent.id.clone(),
            folder: folder.into(),
            ..SessionSummary::default()
        };
        let saved = vec![
            summary("a", &scout, "/work/app"),
            summary("b", &scout, "/work/app/"),
            summary("c", &scout, "/work/site"),
            summary("d", &other, "/work/app"),
            summary("e", &scout, ""),
        ];
        let mut shell = Shell::new(Config::default(), vec![scout.clone(), other.clone()], saved);
        let forgotten = |actions: &[Action]| -> Vec<(String, Option<String>)> {
            let notes = |a: &Action| match a {
                Action::ForgetNotes { agent, project } => Some((agent.clone(), project.clone())),
                _ => None,
            };
            actions.iter().filter_map(notes).collect()
        };
        let mut actions = Vec::new();
        // Another session of the agent is in the project: its notes stay, and the button says nothing of them.
        assert_eq!(shell.alone_in_project("a"), None);
        assert_eq!(shell.delete_warning("a"), "Click again to delete");
        shell.delete_session("a", false, &mut actions);
        assert!(forgotten(&actions).is_empty(), "the agent still works there");
        // The last one there, though another agent has a session in the same folder: they go, and it says so.
        assert_eq!(shell.delete_warning("b"), "Delete with its notes");
        shell.delete_session("b", false, &mut actions);
        assert_eq!(forgotten(&actions), [(scout.id.clone(), Some("/work/app/".to_owned()))]);
        // A session without a folder has no project.
        actions.clear();
        assert_eq!(shell.delete_warning("e"), "Click again to delete");
        shell.delete_session("e", false, &mut actions);
        shell.delete_session("gone already", false, &mut actions);
        assert!(forgotten(&actions).is_empty());
        // An agent whose memory is off loses none: what it noted earlier stays for when it is on again, and
        // the button, which says nothing of notes, is right.
        shell.agents.iter_mut().for_each(|agent| agent.memory = agent.id != other.id);
        assert_eq!(shell.delete_warning("d"), "Click again to delete");
        shell.delete_session("d", false, &mut actions);
        assert!(forgotten(&actions).is_empty());
        // Sessions that could not be read are not listed: one of them may be in the project, so nothing goes.
        shell.unlisted = true;
        assert_eq!(shell.alone_in_project("c"), None);
        assert_eq!(shell.delete_warning("c"), "Click again to delete");
        shell.unlisted = false;
        assert_eq!(shell.delete_warning("c"), "Delete with its notes");
        // With the agent: what it noted of each project its sessions were in, then everything.
        actions.clear();
        shell.delete_agent(&scout.id, &mut actions);
        assert_eq!(forgotten(&actions), [(scout.id.clone(), Some("/work/site".to_owned())), (scout.id.clone(), None)]);
        let after = |first: fn(&Action) -> bool, then: fn(&Action) -> bool| {
            actions.iter().position(first) < actions.iter().position(then)
        };
        assert!(after(
            |a| matches!(a, Action::DeleteAgent(_)),
            |a| matches!(a, Action::ForgetNotes { project: None, .. })
        ));
    }

    #[test]
    fn a_session_given_another_folder_is_told_of_that_projects_notes() {
        let agent = Agent::new("Scout");
        let mut shell = Shell::new(Config::default(), vec![agent.clone()], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        signed_in(&mut shell);
        shell.pending_folder = "/work/app".into();
        shell.send("look around", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        assert_eq!(shell.sessions[0].folder, "/work/app", "the sidebar knows its project");
        shell.agent_event(&session, AgentEvent::Memory("the notes on app".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        // The same folder, written another way, is the same project: what it was told stands.
        shell.set_folder("/work/app/", &mut actions);
        assert_eq!(shell.threads[&session].session.memory.as_deref(), Some("the notes on app"));
        // Another project: its next start reads that one's notes.
        shell.set_folder("/work/site", &mut actions);
        assert_eq!(shell.threads[&session].session.memory, None);
        assert_eq!(shell.sessions[0].folder, "/work/site");
        assert_eq!(shell.alone_in_project(&session), Some((agent.id.as_str(), "/work/site")));
    }

    #[test]
    fn sessions_keep_their_place_until_the_user_moves_them() {
        let (scout, other) = (Agent::new("Scout"), Agent::new("Other"));
        let summary = |id: &str, agent: &Agent, updated| SessionSummary {
            id: id.into(),
            agent: agent.id.clone(),
            updated,
            ..SessionSummary::default()
        };
        // As the store lists them: newest first.
        let saved = vec![
            summary("c", &scout, 30),
            summary("x", &other, 25),
            summary("b", &scout, 20),
            summary("a", &scout, 10),
        ];
        let order = |shell: &Shell| shell.sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>().join(" ");
        let mut shell = Shell::new(Config::default(), vec![scout.clone(), other.clone()], saved.clone());
        let mut actions = Vec::new();
        signed_in(&mut shell);
        shell.start(&mut actions);
        assert_eq!(shell.current.as_deref(), Some("c"), "the one that changed last opens");

        // A session at work stays where it is, however much it says.
        shell
            .threads
            .insert("a".into(), Thread::new(Session { id: "a".into(), agent: scout.id.clone(), ..Session::default() }));
        shell.agent_event("a", AgentEvent::Text("Still here.".into()), &mut actions);
        assert_eq!(order(&shell), "c x b a");
        assert_eq!(shell.sessions[3].preview, "Still here.", "though what it shows is current");

        // A drag moves one among its agent's sessions only, down or up, and never past the ends.
        shell.move_session("c", 2);
        assert_eq!(order(&shell), "x b a c");
        shell.move_session("c", 0);
        assert_eq!(order(&shell), "x c b a");
        shell.move_session("b", 9);
        assert_eq!(order(&shell), "x c a b");
        shell.move_session("gone", 0);
        actions.clear();
        shell.keep_order(&mut actions);
        assert!(matches!(&actions[..], [Action::SaveConfig]));
        assert_eq!(shell.config.session_order, ["x", "c", "a", "b"]);

        // The next start has them in that order, with one started since on top; the latest still opens.
        let mut saved = saved;
        saved.insert(0, summary("new", &scout, 40));
        saved[1].updated = 5;
        let mut again = Shell::new(shell.config.clone(), vec![scout, other], saved);
        assert_eq!(order(&again), "new x c a b");
        again.start(&mut Vec::new());
        assert_eq!(again.current.as_deref(), Some("new"));
    }

    /// Draws one frame of `shell` at 1440 by 900 with the mouse at `mouse`,
    /// released there this frame when `click`.
    fn frame(shell: &mut Shell, ui: &mut Ui, mouse: (f32, f32), click: bool) {
        (ui.mouse, ui.press_pos, ui.released) = (mouse, mouse, click);
        paint(shell, ui);
    }

    /// Draws one frame of `shell` at 1440 by 900 with the mouse as `ui` has it.
    pub(super) fn paint(shell: &mut Shell, ui: &mut Ui) {
        paints(shell, ui, 1);
    }

    /// Draws `frames` such frames: time for the view to ease where it is headed.
    fn paints(shell: &mut Shell, ui: &mut Ui, frames: usize) {
        paints_at(shell, ui, (1440.0, 900.0), frames);
    }

    /// Draws `frames` frames of `shell` in a window `size` large.
    fn paints_at(shell: &mut Shell, ui: &mut Ui, size: (f32, f32), frames: usize) {
        let fonts = crate::text::Fonts::load();
        let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
        let view = Rect::new(0.0, 0.0, size.0, size.1);
        for _ in 0..frames {
            let mut instances = Vec::new();
            ui.begin(0.016, 1.0);
            let mut p =
                Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, Scheme::Black.palette());
            shell.draw(&mut p, ui, view, Scheme::Black, &mut Vec::new());
            ui.end();
        }
    }

    #[test]
    fn an_open_list_is_not_left_behind_by_its_button() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut ui = Ui::default();
        let anchor = Rect::new(900.0, 300.0, 240.0, 40.0);
        let open = |shell: &mut Shell, ui: &mut Ui| {
            shell.open_menu(Menu::NotifyWhen, anchor);
            ui.mouse = (10.0, 10.0);
            paint(shell, ui);
            shell.menu.as_ref().expect("it stays open while nothing happens").rect
        };
        // The wheel turned on the list is the list's: it stays.
        let list = open(&mut shell, &mut ui);
        assert!(list.h > 60.0 && !list.contains((10.0, 10.0)), "drawn under its button: {list:?}");
        (ui.mouse, ui.scroll) = ((list.x + 20.0, list.y + 20.0), 120.0);
        paint(&mut shell, &mut ui);
        assert!(shell.menu.is_some());
        // Turned beside it, what is there scrolls and the button with it: the list goes.
        (ui.mouse, ui.scroll) = ((list.x - 200.0, list.y + 20.0), 120.0);
        paint(&mut shell, &mut ui);
        assert!(shell.menu.is_none());
        // Sideways counts the same, and the mouse merely moving does not.
        open(&mut shell, &mut ui);
        ui.mouse = (list.x - 200.0, list.y + 20.0);
        paint(&mut shell, &mut ui);
        assert!(shell.menu.is_some());
        ui.scroll_x = -40.0;
        paint(&mut shell, &mut ui);
        assert!(shell.menu.is_none());
        // A window of another size lays everything out anew; one of the same size does not.
        open(&mut shell, &mut ui);
        paints_at(&mut shell, &mut ui, (1440.0, 900.0), 2);
        assert!(shell.menu.is_some());
        paints_at(&mut shell, &mut ui, (1200.0, 900.0), 1);
        assert!(shell.menu.is_none());
    }

    /// Two agents, the first with the finished sessions `a` and `b` on a Claude account, `a` open.
    fn two_agents() -> (Shell, Agent, Agent) {
        let (scout, press) = (Agent { created: 1, ..Agent::new("Scout") }, Agent::new("Press"));
        let mut shell = Shell::new(Config::default(), vec![scout.clone(), press.clone()], Vec::new());
        signed_in(&mut shell);
        shell.choose_agent(&scout.id, &mut Vec::new());
        for id in ["b", "a"] {
            let mut session = Session { id: id.into(), title: id.into(), ..Session::new(&scout.id) };
            session.prompt("Find the bug", "");
            shell.sessions.insert(0, session.summary());
            shell.threads.insert(id.into(), Thread::new(session));
        }
        shell.current = Some("a".into());
        (shell, scout, press)
    }

    #[test]
    fn a_session_given_to_another_agent_goes_on_there() {
        let (mut shell, scout, press) = two_agents();
        let mut actions = Vec::new();
        shell.mark_place();
        shell.threads.get_mut("a").expect("open").live = true;
        shell.give_session("a", &press.id, 0, &mut actions);
        // The user goes along with the open one; its process and what they allowed it stay behind.
        assert_eq!((shell.agent.as_deref(), shell.current.as_deref()), (Some(press.id.as_str()), Some("a")));
        assert!(actions.iter().any(|action| matches!(action, Action::CloseLive(id) if id == "a")));
        assert!(actions.iter().any(|action| matches!(action, Action::ForgetApprovals(id) if id == "a")));
        let saved = actions.iter().rev().find_map(|action| match action {
            Action::SaveSession(session) => Some(session),
            _ => None,
        });
        assert!(saved.is_some_and(|session| session.id == "a" && session.agent == press.id));
        assert_eq!(shell.sessions.iter().find(|known| known.id == "a").map(|known| &known.agent), Some(&press.id));
        assert!(!shell.threads["a"].live && shell.history.is_at(&press.id, "a", None));
        // It never chose what to think with: that is what its first agent did, whatever the other does.
        assert_eq!(shell.threads["a"].session.provider, scout.connection);

        // One that is not looked at leaves the user where they are.
        shell.give_session("a", &scout.id, 1, &mut actions);
        shell.give_session("b", &press.id, 0, &mut actions);
        assert_eq!((shell.agent.as_deref(), shell.current.as_deref()), (Some(scout.id.as_str()), Some("a")));
        assert_eq!(shell.threads["b"].session.agent, press.id);

        // Only what is finished moves, and nowhere there is no agent.
        for unfinished in [
            (|thread: &mut Thread| thread.busy = true) as fn(&mut Thread),
            |thread| thread.background_task("t".into(), "cargo test".into(), false),
            |thread| thread.desk.due = true,
        ] {
            let (mut shell, scout, press) = two_agents();
            unfinished(shell.threads.get_mut("a").expect("open"));
            actions.clear();
            shell.give_session("a", &press.id, 0, &mut actions);
            assert!(shell.threads["a"].session.agent == scout.id && actions.is_empty());
        }
        actions.clear();
        shell.give_session("a", "gone", 0, &mut actions);
        shell.give_session("gone", &press.id, 0, &mut actions);
        shell.give_session("a", &scout.id, 0, &mut actions);
        assert!(actions.is_empty() && shell.threads["a"].session.agent == scout.id);
    }

    #[test]
    fn the_next_message_says_whose_a_given_session_is() {
        let (mut shell, _, press) = two_agents();
        let mut actions = Vec::new();
        let session = &mut shell.threads.get_mut("a").expect("open").session;
        (session.remote, session.account) = ("r1".into(), Connection::CLAUDE_AGENT.into());
        shell.give_session("a", &press.id, 0, &mut actions);
        let mut sends = |shell: &mut Shell, text: &str| {
            actions.clear();
            shell.send(text, false, Vec::new(), &mut actions);
            shell.agent_event("a", AgentEvent::TurnEnded { problem: None }, &mut Vec::new());
            let sent = actions.iter().find_map(|action| match action {
                Action::Send { text, session, agent, .. } => {
                    Some((text.clone(), session.remote.clone(), agent.id.clone()))
                }
                _ => None,
            });
            sent.expect("it goes")
        };
        // A command must stand alone to run; the message after it says it, in the same conversation.
        assert_eq!(sends(&mut shell, "/cost").0, "/cost");
        let (text, remote, agent) = sends(&mut shell, "Go on");
        assert!(text.contains("You are Press.") && text.ends_with("Go on"), "{text}");
        assert_eq!((remote.as_str(), agent), ("r1", press.id.clone()));
        let shown = shell.threads["a"].session.entries.iter().rev().find_map(|entry| match entry {
            atroxabot_core::Entry::User { text, .. } => Some(text.as_str()),
            _ => None,
        });
        assert_eq!(shown, Some("Go on"), "the conversation shows what the user wrote");
        assert_eq!(sends(&mut shell, "And now?").0, "And now?");
        // The user rewrites the agent: the sessions it has are told, each with its next message.
        shell.save_agent(Agent { instructions: "Be brief.".into(), ..press.clone() }, &mut Vec::new());
        let (text, remote, _) = sends(&mut shell, "Go on");
        assert!(text.contains("Be brief.") && text.ends_with("Go on") && remote == "r1", "{text}");
        assert_eq!(sends(&mut shell, "And now?").0, "And now?");
    }

    #[test]
    fn a_session_that_was_not_read_yet_is_given_once_it_is() {
        let (mut shell, scout, press) = two_agents();
        let mut actions = Vec::new();
        let saved = shell.threads.remove("b").expect("there").session;
        shell.give_session("b", &press.id, 0, &mut actions);
        assert!(actions.iter().any(|action| matches!(action, Action::LoadSession(id) if id == "b")));
        assert!(!actions.iter().any(|action| matches!(action, Action::SaveSession(_))), "it would lose its messages");
        assert!(
            shell.sessions.iter().any(|known| known.id == "b" && known.agent == press.id),
            "it shows there at once"
        );
        actions.clear();
        shell.session_loaded("b", Ok(saved.clone()), &mut actions);
        let session = &shell.threads["b"].session;
        assert_eq!((session.agent.as_str(), session.entries.len()), (press.id.as_str(), saved.entries.len() + 1));
        assert!(actions.iter().any(|action| matches!(action, Action::SaveSession(s) if s.agent == press.id)));
        assert_ne!(session.agent, scout.id);
    }

    #[test]
    fn a_session_is_dragged_to_another_agent() {
        let (mut shell, scout, press) = two_agents();
        let mut ui = Ui::default();
        let of = |shell: &Shell, agent: &Agent| {
            let own = shell.sessions.iter().filter(|session| session.agent == agent.id);
            own.map(|session| session.id.clone()).collect::<Vec<_>>().join(" ")
        };
        // The open agent's two sessions, from 184 down, and under its sheet the other agent.
        let (first, other) = ((120.0, 198.0), (120.0, 280.0));
        let take = |shell: &mut Shell, ui: &mut Ui, from: (f32, f32), to: (f32, f32), at: f32| {
            ui.mouse = from;
            ui.press(at);
            paint(shell, ui);
            ui.mouse = to;
            paints(shell, ui, 3);
        };
        let let_go = |shell: &mut Shell, ui: &mut Ui| {
            (ui.down, ui.released) = (false, true);
            paint(shell, ui);
            paints(shell, ui, 90);
        };
        paints(&mut shell, &mut ui, 60);

        // Over the other agent it is that one's to take; Esc leaves all as it was.
        take(&mut shell, &mut ui, first, other, 1.0);
        assert!(shell.over.as_ref().is_some_and(|over| over.agent == press.id && over.takes && over.place == 0));
        assert!(shell.peeked.is_empty(), "it opens for one that stays");
        assert!(shell.drop_drag() && shell.over.is_none());
        let_go(&mut shell, &mut ui);
        assert_eq!((of(&shell, &scout), of(&shell, &press)), ("a b".into(), String::new()));

        // Held there, the agent opens; carried back, the row has its place among its own.
        take(&mut shell, &mut ui, first, other, 2.0);
        paints(&mut shell, &mut ui, 60);
        assert_eq!(shell.peeked, std::slice::from_ref(&press.id));
        ui.mouse = (first.0, first.1 + 30.0);
        paints(&mut shell, &mut ui, 2);
        assert!(shell.over.is_none());
        let_go(&mut shell, &mut ui);
        assert_eq!((of(&shell, &scout), of(&shell, &press)), ("b a".into(), String::new()));
        assert!(shell.peeked.is_empty() && shell.landing.is_none(), "and what opened for it is folded again");

        // Let go over it, that agent has it. The open session is still the other one.
        take(&mut shell, &mut ui, first, other, 3.0);
        let_go(&mut shell, &mut ui);
        assert_eq!((of(&shell, &scout), of(&shell, &press)), ("a".into(), "b".into()));
        assert_eq!((shell.agent.as_deref(), shell.current.as_deref()), (Some(scout.id.as_str()), Some("a")));
        assert!(shell.landing.is_none() && shell.over.is_none());

        // One at work goes nowhere, and the user is told why.
        shell.threads.get_mut("a").expect("open").busy = true;
        take(&mut shell, &mut ui, first, (120.0, 250.0), 4.0);
        assert!(shell.over.as_ref().is_some_and(|over| !over.takes));
        let_go(&mut shell, &mut ui);
        assert_eq!((of(&shell, &scout), of(&shell, &press)), ("a".into(), "b".into()));
        assert_eq!(shell.notices.len(), 1);
    }

    #[test]
    fn a_session_is_dragged_to_its_place_and_a_click_still_opens_one() {
        let scout = Agent::new("Scout");
        let summary = |id: &str, updated| SessionSummary {
            id: id.into(),
            agent: scout.id.clone(),
            title: id.into(),
            updated,
            ..SessionSummary::default()
        };
        let saved = vec![summary("c", 30), summary("b", 20), summary("a", 10)];
        let mut shell = Shell::new(Config::default(), vec![scout.clone()], saved);
        let order = |shell: &Shell| shell.sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>().join(" ");
        let mut ui = Ui::default();
        // The sessions hang under their agent, its lead and "New session": rows of 30, the first from 184 down.
        let row = |index: u8| (120.0, 198.0 + 30.0 * f32::from(index));

        // Held and moved a hair, it is still a click: nothing moves.
        ui.mouse = row(0);
        ui.press(1.0);
        paint(&mut shell, &mut ui);
        ui.mouse.1 += 2.0;
        paint(&mut shell, &mut ui);
        let held = shell.drag.as_ref().expect("the press took hold of it");
        assert!(!held.moved && held.held == sidebar::Held::Session("c".into()));
        // Carried down two rows, the others make room; let go, that is its place.
        ui.mouse = row(2);
        paint(&mut shell, &mut ui);
        paint(&mut shell, &mut ui);
        assert_eq!(order(&shell), "b a c");
        ui.mouse = row(1);
        paint(&mut shell, &mut ui);
        assert_eq!(order(&shell), "b c a");
        (ui.down, ui.released) = (false, true);
        paint(&mut shell, &mut ui);
        assert_eq!(shell.config.session_order, ["b", "c", "a"], "the order is kept with the settings");
        assert!(shell.drag.is_none() && shell.current.is_none(), "letting go opens nothing");
        // It slides into its place, and is a row like the others once it lies there.
        assert_eq!(shell.landing, Some(sidebar::Held::Session("c".into())));
        paints(&mut shell, &mut ui, 60);
        assert!(shell.landing.is_none());

        // Esc while one is carried puts it back where it was, and says nothing to the settings.
        ui.mouse = row(2);
        ui.press(2.0);
        paint(&mut shell, &mut ui);
        ui.mouse = row(0);
        paint(&mut shell, &mut ui);
        paint(&mut shell, &mut ui);
        assert_eq!(order(&shell), "a b c");
        assert!(shell.drop_drag() && !shell.drop_drag(), "there is one to drop, once");
        assert_eq!(order(&shell), "b c a");
        (ui.down, ui.released) = (false, true);
        paint(&mut shell, &mut ui);
        paints(&mut shell, &mut ui, 60);
        assert!(shell.current.is_none() && shell.drag.is_none(), "letting go after it opens nothing");

        // A plain click opens the session under it, and leaves the order alone.
        ui.mouse = row(0);
        ui.press(3.0);
        paint(&mut shell, &mut ui);
        (ui.down, ui.released) = (false, true);
        paint(&mut shell, &mut ui);
        assert_eq!((shell.current.as_deref(), order(&shell).as_str()), (Some("b"), "b c a"));
        assert!(shell.drag.is_none());
    }

    #[test]
    fn an_agent_is_dragged_to_its_place_and_stays_there() {
        let agents: Vec<Agent> = ["Scout", "Writer", "Tester"].map(Agent::new).into();
        let ids: Vec<String> = agents.iter().map(|agent| agent.id.clone()).collect();
        let mut shell = Shell::new(Config::default(), agents.clone(), Vec::new());
        let order = |shell: &Shell| shell.agents.iter().map(|agent| agent.name.clone()).collect::<Vec<_>>().join(" ");
        let mut ui = Ui::default();
        ui.mouse = (-1.0, -1.0);
        paints(&mut shell, &mut ui, 60);
        // The first is open, with its lead and "New session" under it, and the others below that.
        let names: Vec<String> = shell.agents.iter().map(|agent| agent.name.clone()).collect();
        let first = (120.0, 100.0);
        ui.mouse = first;
        ui.press(1.0);
        paint(&mut shell, &mut ui);
        // Carried, it is folded, so that what it goes past is agents: two rows down is the last place.
        ui.mouse.1 += 108.0;
        paints(&mut shell, &mut ui, 60);
        assert_eq!(order(&shell), [names[1].as_str(), &names[2], &names[0]].join(" "));
        (ui.down, ui.released) = (false, true);
        paint(&mut shell, &mut ui);
        let kept = shell.config.agent_order.clone();
        assert_eq!(kept.len(), 3);
        assert!(kept.iter().all(|id| ids.contains(id)));
        // Started again with what was kept, they stand as they were left; one that is new comes after them.
        let mut later = agents;
        later.push(Agent::new("Another"));
        let config = Config { agent_order: kept.clone(), ..Config::default() };
        let shell = Shell::new(config, later, Vec::new());
        let stands: Vec<&String> = shell.agents.iter().map(|agent| &agent.id).collect();
        assert_eq!(stands[..3], kept.iter().collect::<Vec<_>>()[..]);
    }

    #[test]
    fn a_click_on_the_line_of_a_run_opens_its_steps() {
        let mut shell = super::snapshot::shell();
        let mut ui = Ui::default();
        ui.mouse = (-1.0, -1.0);
        paints(&mut shell, &mut ui, 60);
        let next = shell.thread().map_or(0, |thread| thread.session.entries.len());
        let tall = |shell: &Shell| shell.thread().map_or(0.0, |thread| thread.top_of(next));
        let folded = tall(&shell);
        // "Ran a command, read a file, made an edit": under the words before it, at the left of the column.
        let line = (560.0, 255.0);
        let click = |shell: &mut Shell, ui: &mut Ui, at: f32| {
            ui.mouse = line;
            ui.press(at);
            paint(shell, ui);
            (ui.down, ui.released) = (false, true);
            paint(shell, ui);
        };
        click(&mut shell, &mut ui, 1.0);
        paints(&mut shell, &mut ui, 1);
        let begun = tall(&shell);
        paints(&mut shell, &mut ui, 60);
        let open = tall(&shell);
        // Three rows of 28, and the lines of the edit the user had opened before.
        assert!(open > folded + 84.0 && begun > folded && begun < open, "{folded}, {begun}, {open}");
        // At the end of the page it opens downwards, as far as its line stays in sight: where the mouse is.
        click(&mut shell, &mut ui, 3.0);
        paints(&mut shell, &mut ui, 60);
        assert!((tall(&shell) - folded).abs() < 0.01, "and folds them again: {folded}, {open}, {}", tall(&shell));
        ui.mouse = (-1.0, -1.0);
        paints(&mut shell, &mut ui, 60);
        assert!(!ui.animating, "at rest nothing is drawn");
    }

    #[test]
    fn choosing_an_agent_folds_one_as_the_other_opens() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Alma"), Agent::new("Bodo")], Vec::new());
        let mut ui = Ui::default();
        ui.mouse = (-1.0, -1.0);
        paints(&mut shell, &mut ui, 60);
        assert!(!ui.animating, "at rest nothing is drawn");
        let (open, other) = (shell.agent.clone().expect("one is chosen"), shell.agents[1].id.clone());
        shell.select_agent(&other, &mut Vec::new());
        paints(&mut shell, &mut ui, 1);
        assert!(ui.animating && shell.agent.as_deref() == Some(other.as_str()) && open != other);
        // Quick: half a second later all of it is where it belongs.
        paints(&mut shell, &mut ui, 32);
        assert!(!ui.animating, "it came to rest");
        // Asked for less motion, it is there at once.
        ui.still = true;
        shell.select_agent(&open, &mut Vec::new());
        paints(&mut shell, &mut ui, 1);
        paints(&mut shell, &mut ui, 1);
        assert!(!ui.animating);
    }

    #[test]
    fn what_a_press_opens_stays_when_the_mouse_is_let_go() {
        // Nobody chose a speech model: the microphone, which acts when it is pressed, shows the models.
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        shell.start(&mut Vec::new());
        let mut ui = Ui::default();
        // The first message is written in the middle of the page: that is where the box is.
        let microphone = (1164.0, 491.0);
        frame(&mut shell, &mut ui, microphone, false);
        assert!(shell.modal.is_none());
        ui.press(1.0);
        paint(&mut shell, &mut ui);
        assert!(matches!(shell.modal, Some(Modal::Settings(_))), "the press shows the models");
        paint(&mut shell, &mut ui);
        (ui.down, ui.released) = (false, true);
        paint(&mut shell, &mut ui);
        paint(&mut shell, &mut ui);
        assert!(shell.modal.is_some(), "letting go of that press leaves them there");
        assert!(!shell.speaking_here(), "and nothing listens");

        // A click beside them still puts them away, and one that began on them does not.
        ui.mouse = (720.0, 450.0);
        ui.press(2.0);
        paint(&mut shell, &mut ui);
        ui.mouse = (1400.0, 880.0);
        (ui.down, ui.released) = (false, true);
        paint(&mut shell, &mut ui);
        assert!(shell.modal.is_some(), "a drag from inside to outside is no click beside them");
        ui.press(3.0);
        paint(&mut shell, &mut ui);
        (ui.down, ui.released) = (false, true);
        paint(&mut shell, &mut ui);
        assert!(shell.modal.is_none(), "a click beside them closes them");
    }

    #[test]
    fn the_settings_answer_where_they_are_drawn() {
        use super::settings::Adding;
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut ui = Ui::default();
        shell.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::General))));
        let tab = |shell: &Shell| match &shell.modal {
            Some(Modal::Settings(page)) => page.tab(),
            _ => panic!("the settings are open"),
        };
        frame(&mut shell, &mut ui, (-1.0, -1.0), false);
        // A page is a click in the list at the left.
        frame(&mut shell, &mut ui, (300.0, 241.0), true);
        assert_eq!(tab(&shell), Tab::Notifications);
        paints(&mut shell, &mut ui, 40);
        // A switch flips from anywhere on its row, also from its words.
        frame(&mut shell, &mut ui, (520.0, 319.0), true);
        assert!(shell.config.notifications.silent, "Play a sound");
        // A choice opens its list where it stands, and choosing nothing leaves it.
        frame(&mut shell, &mut ui, (1100.0, 265.0), true);
        assert!(shell.menu_open(Menu::NotifyWhen));
        shell.menu = None;
        // What scrolled away under the title is not there to be clicked.
        frame(&mut shell, &mut ui, (800.0, 500.0), false);
        ui.scroll = 60.0;
        paints(&mut shell, &mut ui, 60);
        let before = shell.config.notifications.clone();
        for y in (100..160).step_by(3) {
            frame(&mut shell, &mut ui, (700.0, y as f32), true);
        }
        assert_eq!(shell.config.notifications, before);
        frame(&mut shell, &mut ui, (520.0, 280.0), true);
        assert!(!shell.config.notifications.silent, "the page did scroll: the same row is higher up");

        // Enter is the button of a form, once it has what it needs.
        let fill = |shell: &mut Shell, ui: &mut Ui, text: &str| {
            let Some(Modal::Settings(page)) = &mut shell.modal else { panic!("the settings are open") };
            page.enter(super::settings::KEY, text);
            frame(shell, ui, (-1.0, -1.0), false);
        };
        let mut calls = Settings::new(Tab::Calls);
        calls.add(Adding::Voice(0));
        shell.modal = Some(Modal::Settings(Box::new(calls)));
        fill(&mut shell, &mut ui, "  ");
        assert_eq!(shell.config.voice.fish_key, None, "there is no key yet");
        fill(&mut shell, &mut ui, "a key");
        assert_eq!(shell.config.voice.fish_key.as_deref(), Some("a key"));
    }

    #[test]
    fn a_modal_survives_the_click_that_opens_it() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut ui = Ui::default();
        frame(&mut shell, &mut ui, (-1.0, -1.0), false);
        assert!(shell.modal.is_none());
        // Settings, the first icon at the foot of the sidebar.
        frame(&mut shell, &mut ui, (23.0, 877.0), true);
        assert!(matches!(shell.modal, Some(Modal::Settings(_))), "the click opens the settings");
        frame(&mut shell, &mut ui, (23.0, 877.0), false);
        assert!(shell.modal.is_some(), "and they stay open");
        // A click inside leaves them open; one outside closes them.
        frame(&mut shell, &mut ui, (720.0, 450.0), true);
        assert!(shell.modal.is_some());
        frame(&mut shell, &mut ui, (1400.0, 880.0), true);
        assert!(shell.modal.is_none(), "a click outside closes them");

        // The same for the agent editor, opened from the plus over the agents.
        frame(&mut shell, &mut ui, (237.0, 52.0), true);
        assert!(matches!(shell.modal, Some(Modal::Agent(_))), "the plus opens the editor");
        frame(&mut shell, &mut ui, (237.0, 52.0), false);
        assert!(shell.modal.is_some());
        frame(&mut shell, &mut ui, (1400.0, 880.0), true);

        // And for the spotlight, the statistics and the side panel's switch.
        frame(&mut shell, &mut ui, (207.0, 52.0), true);
        assert!(matches!(shell.modal, Some(Modal::Spotlight(_))), "the magnifier opens the spotlight");
        frame(&mut shell, &mut ui, (207.0, 52.0), false);
        assert!(shell.modal.is_some());
        frame(&mut shell, &mut ui, (1400.0, 880.0), true);
        frame(&mut shell, &mut ui, (55.0, 877.0), true);
        assert!(matches!(shell.modal, Some(Modal::Stats(_))), "the chart opens the statistics");
        frame(&mut shell, &mut ui, (1400.0, 880.0), false);
        frame(&mut shell, &mut ui, (1400.0, 880.0), true);
        assert!(shell.modal.is_none() && !shell.config.panel);
        frame(&mut shell, &mut ui, (1405.0, 62.0), true);
        assert!(shell.config.panel, "the last icon of the top bar opens the side panel");
    }

    #[test]
    fn a_session_is_renamed_and_its_effort_is_never_left_open() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let mut info = ClaudeInfo::default();
        info.account.email = "me@example.com".into();
        info.models = vec![atroxabot_core::ClaudeModel {
            value: "default".into(),
            resolved: "claude-sonnet-5-5".into(),
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            ..atroxabot_core::ClaudeModel::default()
        }];
        shell.claude_info(Connection::CLAUDE_AGENT, Ok(info));
        shell.send("Find the bug", false, Vec::new(), &mut actions);
        let effort = actions.iter().find_map(|a| match a {
            Action::Send { agent, .. } => Some(agent.effort.clone()),
            _ => None,
        });
        assert_eq!(effort.as_deref(), Some("high"), "Sonnet starts at high; nothing is left to an auto level");

        let rename = |shell: &mut Shell, text: &str, keep: bool| {
            let mut editor = Editor::default();
            editor.insert(text);
            shell.renaming = Some(editor);
            let mut actions = Vec::new();
            shell.finish_rename(keep, &mut actions);
            actions.iter().any(|a| matches!(a, Action::SaveSession(_)))
        };
        assert!(rename(&mut shell, "  Parser   bug ", true), "the new title is saved");
        assert_eq!(
            (shell.sessions[0].title.as_str(), shell.thread().unwrap().session.title.as_str()),
            ("Parser bug", "Parser bug")
        );
        assert!(
            !rename(&mut shell, "Dropped", false) && !rename(&mut shell, "   ", true),
            "Esc and an empty name keep the old one"
        );
        assert_eq!(shell.sessions[0].title, "Parser bug");
    }

    #[test]
    fn what_a_reply_used_is_logged_apart_from_its_session() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        signed_in(&mut shell);
        shell.send("Find the bug", false, Vec::new(), &mut actions);
        let session = shell.current.clone().expect("a session");
        actions.clear();
        let call =
            atroxabot_core::ToolUse { id: "t".into(), name: "Read".into(), ..atroxabot_core::ToolUse::default() };
        shell.agent_event(&session, AgentEvent::ToolCall(call), &mut actions);
        shell.agent_event(&session, replied("claude-opus-5-5", Usage::new(1_200, 40)), &mut actions);
        let logged: Vec<_> =
            actions.iter().filter_map(|a| if let Action::LogUsage(record) = a { Some(record) } else { None }).collect();
        assert_eq!(logged.len(), 1, "one line per reply");
        let record = logged[0];
        assert_eq!((record.provider.as_str(), record.provider_name.as_str()), (Connection::CLAUDE_AGENT, "Claude"));
        assert_eq!(record.provider_mark, "claude", "its mark is kept for when it is gone");
        assert_eq!((record.input, record.output, record.prompts, record.tools.len()), (1_200, 40, 1, 1));
        assert_eq!(record.session, session);
        // A turn that used nothing (a command, a dropped connection) logs nothing.
        actions.clear();
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.send("/compact", false, Vec::new(), &mut actions);
        actions.clear();
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        shell.agent_event(&session, replied("", Usage::default()), &mut actions);
        assert!(!actions.iter().any(|a| matches!(a, Action::LogUsage(_))));
        // Limits are kept as they come in.
        let limits = Limits { at: 5, status: "allowed".into(), ..Limits::default() };
        shell.agent_event(&session, AgentEvent::Limits(limits), &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::SaveLimits(kept) if kept.len() == 1)));
    }

    #[test]
    fn a_turn_claude_code_starts_by_itself_shows_as_working() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        signed_in(&mut shell);
        shell.send("Start the build in the background", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        shell.agent_event(&session, AgentEvent::Text("Started.".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(!shell.is_busy());
        // The build ends; Claude Code says so, starts a turn of its own and thinks before it writes.
        let note = "A background task finished: Build it";
        shell.agent_event(&session, AgentEvent::Note(note.into()), &mut actions);
        shell.agent_event(&session, AgentEvent::Working, &mut actions);
        assert!(shell.is_busy(), "working from the moment Claude Code says so");
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        shell.agent_event(&session, AgentEvent::Status("Thinking…".into()), &mut actions);
        let thread = &shell.threads[&session];
        assert!(thread.busy && thread.status == "Thinking…", "working, and saying what at");
        let entries = &thread.session.entries;
        assert!(matches!(&entries[entries.len() - 2], Entry::Note { text } if text == note), "why it went on");
        assert!(matches!(entries.last(), Some(Entry::Reply(reply)) if reply.blocks.is_empty()));
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(!shell.is_busy());
    }

    #[test]
    fn subagents_that_go_on_after_the_turn_show_as_work_and_can_be_stopped() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        signed_in(&mut shell);
        shell.send("Have two helpers look", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        let helpers = |ids: &[&str]| AgentEvent::Subagents(ids.iter().map(|&id| id.to_owned()).collect());
        shell.agent_event(&session, AgentEvent::Text("They are on it.".into()), &mut actions);
        shell.agent_event(&session, helpers(&["a", "b"]), &mut actions);
        // While its own turn runs, that is what stops, and they go on.
        actions.clear();
        shell.stop_what_works(&mut actions);
        assert!(matches!(actions[..], [Action::Stop(_)]));
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        let works = |shell: &Shell| (shell.threads[&session].works(), shell.is_busy());
        assert_eq!(works(&shell), (true, true), "the square stays, and the computer awake");
        // Esc is no way to lose them; the square stops each.
        actions.clear();
        shell.stop(&mut actions);
        assert!(actions.is_empty());
        shell.stop_what_works(&mut actions);
        let stopped: Vec<&str> = actions
            .iter()
            .map(|action| match action {
                Action::StopTask { call, .. } => call.as_str(),
                _ => panic!("nothing else"),
            })
            .collect();
        assert_eq!(stopped, ["a", "b"]);
        shell.agent_event(&session, helpers(&["b"]), &mut actions);
        assert_eq!(works(&shell), (true, true));
        shell.agent_event(&session, helpers(&[]), &mut actions);
        assert_eq!(works(&shell), (false, false));
        // A command left running, a server say, is there and no work.
        let server = AgentEvent::Background { id: "c".into(), what: "pnpm dev".into(), ended: false };
        shell.agent_event(&session, server, &mut actions);
        assert!(shell.threads[&session].at_work());
        assert_eq!(works(&shell), (false, false));
    }

    #[test]
    fn another_claude_account_is_told_what_was_said() {
        let (mut shell, mut actions) = two_claude_accounts();
        shell.send("Hello", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::Text("Hi there.".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);

        // The same account simply carries on.
        actions.clear();
        shell.send("More", false, Vec::new(), &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::Send { text, .. } if text == "More")));
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);

        // The other account has no history of it: it gets the gist, and its own session.
        shell.choose(Menu::Provider, "work", &mut actions);
        actions.clear();
        shell.send("And now?", false, Vec::new(), &mut actions);
        let taken_over = actions.iter().find_map(|a| match a {
            Action::Send { text, session, .. } => Some((text.clone(), session.remote.clone(), session.account.clone())),
            _ => None,
        });
        let (text, remote, account) = taken_over.expect("the message is sent");
        assert!(text.contains("User: Hello") && text.contains("You: Hi there.") && text.ends_with("And now?"));
        assert_eq!((remote.as_str(), account.as_str()), ("", "work"));
    }

    #[test]
    fn each_session_keeps_its_model_effort_and_draft() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let mut info = ClaudeInfo::default();
        info.account.email = "me@example.com".into();
        let model = |value: &str, resolved: &str| atroxabot_core::ClaudeModel {
            value: value.into(),
            resolved: resolved.into(),
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            ..atroxabot_core::ClaudeModel::default()
        };
        info.models = vec![model("default", "claude-sonnet-5-5"), model("haiku", "claude-haiku-5-5")];
        shell.claude_info(Connection::CLAUDE_AGENT, Ok(info));
        let sent = |actions: &[Action]| {
            actions.iter().find_map(|a| match a {
                Action::Send { agent, .. } => Some((agent.model.clone(), agent.effort.clone())),
                _ => None,
            })
        };

        // The first session answers with Haiku at low effort.
        shell.send("One", false, Vec::new(), &mut actions);
        let first = shell.current.clone().unwrap();
        shell.agent_event(&first, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.choose(Menu::Model, "haiku", &mut actions);
        let mut agent = shell.agent_in_use().unwrap();
        agent.effort = "low".into();
        shell.choose_thinking(agent, &mut actions);
        shell.show_draft();
        shell.composer.editor.insert("half a thought");

        // A second one is set back to the default model; the first keeps its own.
        shell.new_session();
        shell.show_draft();
        assert!(shell.composer.editor.text().is_empty(), "a new session starts with an empty message box");
        actions.clear();
        shell.send("Two", false, Vec::new(), &mut actions);
        assert_eq!(sent(&actions), Some(("haiku".into(), "low".into())), "a new session starts with the last choice");
        let second = shell.current.clone().unwrap();
        shell.agent_event(&second, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.choose(Menu::Model, "default", &mut actions);
        assert_eq!(shell.agent_in_use().unwrap().model, "");

        shell.open_session(&first, &mut actions);
        shell.show_draft();
        let agent = shell.agent_in_use().unwrap();
        assert_eq!((agent.model.as_str(), agent.effort.as_str()), ("haiku", "low"));
        assert_eq!(shell.composer.editor.text(), "half a thought");
        actions.clear();
        shell.send("Three", false, Vec::new(), &mut actions);
        assert_eq!(sent(&actions), Some(("haiku".into(), "low".into())));
        shell.agent_event(&first, AgentEvent::TurnEnded { problem: None }, &mut actions);

        shell.open_session(&second, &mut actions);
        actions.clear();
        shell.send("Four", false, Vec::new(), &mut actions);
        // The default, named in full: Claude Code is not left to its own settings.
        assert_eq!(
            sent(&actions),
            Some(("claude-sonnet-5-5".into(), "low".into())),
            "Sonnet, at the effort it was left with"
        );
        // Its process was started with Haiku: it takes the new model as it runs, and is not closed for it.
        assert!(!actions.iter().any(|a| matches!(a, Action::CloseLive(_))));
    }

    #[test]
    fn the_conversation_says_where_it_went_on_with_another_model_or_effort() {
        let (mut shell, mut actions) = two_claude_accounts();
        let model = |value: &str, resolved: &str, description: &str| atroxabot_core::ClaudeModel {
            value: value.into(),
            resolved: resolved.into(),
            description: description.into(),
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            ..atroxabot_core::ClaudeModel::default()
        };
        for account in [Connection::CLAUDE_AGENT, "work"] {
            let mut info = ClaudeInfo::default();
            info.account.email = "me@example.com".into();
            info.models = vec![
                model("default", "claude-sonnet-5-5", "Sonnet 5.5 · Everyday"),
                model("haiku", "claude-haiku-5-5", "Haiku 5.5 · Fast"),
            ];
            shell.claude_info(account, Ok(info));
        }
        let notes = |shell: &Shell, session: &str| -> Vec<String> {
            let said = |entry: &Entry| match entry {
                Entry::Note { text } => Some(text.clone()),
                _ => None,
            };
            shell.threads[session].session.entries.iter().filter_map(said).collect()
        };
        let mut say = |shell: &mut Shell, text: &str| {
            shell.send(text, false, Vec::new(), &mut actions);
            let session = shell.current.clone().unwrap();
            shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
            shell.agent_event(&session, AgentEvent::Text("Done.".into()), &mut actions);
            shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
            session
        };
        // Nothing changed: nothing is said, at the first message or the next.
        let session = say(&mut shell, "One");
        say(&mut shell, "Two");
        assert!(notes(&shell, &session).is_empty());
        let mut actions = Vec::new();
        // Another model, then another effort: each said once, before the message that went with it.
        shell.choose(Menu::Model, "haiku", &mut actions);
        say(&mut shell, "Three");
        say(&mut shell, "Four");
        let mut agent = shell.agent_in_use().unwrap();
        agent.effort = "low".into();
        shell.choose_thinking(agent, &mut actions);
        say(&mut shell, "Five");
        assert_eq!(notes(&shell, &session), ["Haiku 5.5 · Medium from here", "Haiku 5.5 · Low from here"]);
        let entries = &shell.threads[&session].session.entries;
        assert!(matches!(&entries[4..6], [Entry::Note { .. }, Entry::User { text, .. }] if text == "Three"));
        // Another account: named too.
        shell.choose(Menu::Provider, "work", &mut actions);
        say(&mut shell, "Six");
        assert_eq!(notes(&shell, &session).last().map(String::as_str), Some("Work · Haiku 5.5 · Low from here"));
        // A fork that goes on as its session did says nothing; `/clear` starts over.
        shell.fork(Cut::After(1), &mut actions);
        let fork = say(&mut shell, "Seven");
        assert_eq!(notes(&shell, &fork).len(), 1, "only where it was forked from: {:?}", notes(&shell, &fork));
    }

    /// What an MCP server asks rides on the approval card as the server's: a yes to its page opens the page,
    /// and a no tells it only no, leaving what the user wrote for the agent.
    #[test]
    fn an_mcp_servers_request_is_answered_as_its_own() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let first = working(&mut shell, &mut actions);
        let page = atroxabot_core::Ask {
            id: "e1".into(),
            tool: "a page".into(),
            from: "linear".into(),
            link: "https://linear.app/auth".into(),
            summary: "https://linear.app/auth".into(),
            ..atroxabot_core::Ask::default()
        };
        shell.agent_event(&first, AgentEvent::Permission(page), &mut actions);
        actions.clear();
        shell.decide(Verdict::Allow, &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::OpenLink(url) if url == "https://linear.app/auth")));
        assert!(
            actions.iter().any(|a| matches!(a, Action::Decide { ask, verdict: Verdict::Allow, .. } if ask == "e1"))
        );

        let go = atroxabot_core::Ask {
            id: "e2".into(),
            tool: "your go-ahead".into(),
            from: "linear".into(),
            ..atroxabot_core::Ask::default()
        };
        shell.agent_event(&first, AgentEvent::Permission(go), &mut actions);
        shell.composer.editor.insert("use the staging board");
        actions.clear();
        shell.deny(&mut actions);
        assert!(
            actions.iter().any(|a| matches!(a, Action::Decide { verdict: Verdict::Deny(why), .. } if why.is_empty()))
        );
        assert!(!actions.iter().any(|a| matches!(a, Action::OpenLink(_))), "a no opens nothing");
        assert_eq!(shell.composer.editor.text(), "use the staging board", "what was written stays");
    }

    /// The session goes on with the model its provider put in place of the one that declined, and offers the
    /// commands its own process lists.
    #[test]
    fn a_fallback_model_and_the_sessions_own_commands() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let first = working(&mut shell, &mut actions);
        shell.agent_event(&first, AgentEvent::Model("claude-opus-4-8".into()), &mut actions);
        assert_eq!(shell.threads[&first].session.model, "claude-opus-4-8");
        let listed = vec![("deploy".to_owned(), "Ship it".to_owned())];
        shell.agent_event(&first, AgentEvent::Commands(listed.clone()), &mut actions);
        assert_eq!(shell.threads[&first].commands, Some(listed));
    }

    /// What Claude Code runs in the background keeps its process up when the user looks elsewhere.
    #[test]
    fn a_session_running_something_in_the_background_keeps_its_process() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let first = working(&mut shell, &mut actions);
        let task = |id: &str, ended: bool| AgentEvent::Background {
            id: id.into(),
            what: if ended { String::new() } else { format!("Watch build {id}") },
            ended,
        };
        shell.agent_event(&first, task("b1", false), &mut actions);
        shell.agent_event(&first, task("b2", false), &mut actions);
        shell.agent_event(&first, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.agent_event(&first, task("b1", true), &mut actions);
        let running =
            |shell: &Shell| shell.threads[&first].background.iter().map(|t| t.what.clone()).collect::<Vec<_>>();
        assert_eq!(running(&shell), ["Watch build b2"]);
        let closes = |actions: &[Action]| actions.iter().any(|a| matches!(a, Action::CloseLive(s) if *s == first));

        // Leaving it for a new session, or for another one, leaves its process be.
        actions.clear();
        shell.new_session();
        shell.send("Meanwhile", false, Vec::new(), &mut actions);
        let second = shell.current.clone().unwrap();
        shell.agent_event(&second, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.open_session(&first, &mut actions);
        shell.open_session(&second, &mut actions);
        assert!(!closes(&actions), "it still runs b2");

        // Once nothing runs, it is closed like any other left with nothing to do: after a while.
        shell.agent_event(&first, task("b2", true), &mut actions);
        shell.open_session(&first, &mut actions);
        shell.open_session(&second, &mut actions);
        assert!(!closes(&actions));
        shell.rest(unix_now() + 24 * 60 * 60, &mut actions);
        assert!(closes(&actions));

        // A process that ends with a task running says so in the conversation.
        shell.agent_event(&first, task("b3", false), &mut actions);
        let notes = |shell: &Shell| {
            shell.threads[&first].session.entries.iter().filter(|e| matches!(e, Entry::Note { .. })).count()
        };
        let before = notes(&shell);
        shell.agent_event(&first, AgentEvent::Disconnected(None), &mut actions);
        assert_eq!(notes(&shell), before + 1);
        assert!(shell.threads[&first].background.is_empty());
    }

    #[test]
    fn the_app_wakes_when_the_open_sessions_cache_runs_out() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        shell.config.panel = true;
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        shell.agent_event(&session, replied("claude-x", Usage::new(250_000, 10)), &mut actions);
        let until = unix_now() + 3_000;
        shell.agent_event(&session, AgentEvent::Cached(until), &mut actions);
        assert_eq!(shell.cache_turns(), None, "at work, every request keeps it");
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert_eq!(shell.cache_turns(), Some(until));
        assert!(shell.next_wake().is_some_and(|at| at <= until));
        // Nothing to wake for once it ran out, or while the panel that says so is closed.
        shell.threads.get_mut(&session).expect("open").session.cached_until = 1;
        assert_eq!(shell.cache_turns(), None);
        shell.threads.get_mut(&session).expect("open").session.cached_until = until;
        shell.config.panel = false;
        assert_eq!(shell.cache_turns(), None);
    }

    /// Another model goes to the process that runs: it is not closed for it, and what it runs stays.
    #[test]
    fn another_model_keeps_the_process_and_what_it_runs() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        let watch = AgentEvent::Background { id: "b1".into(), what: "Watch the build".into(), ended: false };
        shell.agent_event(&session, watch, &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        actions.clear();
        shell.choose(Menu::Model, "haiku", &mut actions);
        shell.send("And now?", false, Vec::new(), &mut actions);
        let model = actions.iter().find_map(|a| match a {
            Action::Send { agent, .. } => Some(agent.model.clone()),
            _ => None,
        });
        assert_eq!(model.as_deref(), Some("haiku"));
        assert!(!actions.iter().any(|a| matches!(a, Action::CloseLive(_))));
        assert_eq!(shell.threads[&session].background.len(), 1, "the build is still watched");
    }

    /// Nor is a process with nothing to do closed for another model or effort: it takes them as it runs,
    /// asked with the next message. Another provider is another process.
    #[test]
    fn another_model_or_effort_keeps_an_idle_process() {
        let mut config = Config::default();
        config.connections.push(Connection { id: "or".into(), kind: ConnectionKind::OpenAi, ..Connection::default() });
        let mut shell = Shell::new(config, vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        let mut info = ClaudeInfo::default();
        info.account.email = "me@example.com".into();
        let model = |value: &str, resolved: &str| atroxabot_core::ClaudeModel {
            value: value.into(),
            resolved: resolved.into(),
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            ..atroxabot_core::ClaudeModel::default()
        };
        info.models = vec![model("default", "claude-sonnet-5-5"), model("haiku", "claude-haiku-5-5")];
        shell.claude_info(Connection::CLAUDE_AGENT, Ok(info));
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(!shell.threads[&session].at_work());
        actions.clear();
        shell.choose(Menu::Model, "haiku", &mut actions);
        let mut agent = shell.agent_in_use().expect("agent");
        agent.effort = "high".into();
        shell.choose_thinking(agent, &mut actions);
        assert!(!actions.iter().any(|a| matches!(a, Action::CloseLive(_))), "the process that runs is kept");
        assert!(shell.threads[&session].live);
        let own = shell.selected_agent().expect("agent");
        assert_eq!((own.model.as_str(), own.effort.as_str()), ("haiku", "high"), "its next sessions start so");
        shell.send("And now?", false, Vec::new(), &mut actions);
        let sent = actions.iter().find_map(|a| match a {
            Action::Send { agent, .. } => Some((agent.model.clone(), agent.effort.clone())),
            _ => None,
        });
        assert_eq!(sent, Some(("haiku".into(), "high".into())), "which is asked for them with the message");
        assert!(!actions.iter().any(|a| matches!(a, Action::CloseLive(_))));
        // Through another provider nothing of that process is of use.
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        actions.clear();
        shell.choose(Menu::Provider, "or", &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::CloseLive(closed) if *closed == session)));
        assert!(!shell.threads[&session].live);
    }

    #[test]
    fn claude_guesses_the_next_message_and_tab_takes_it() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        let guess = |text: &str| AgentEvent::Suggestion(text.into());
        // During a turn a guess is stale before it could be read.
        shell.agent_event(&session, guess("Too early"), &mut actions);
        assert_eq!(shell.suggestion_shown(), None);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.agent_event(&session, guess("Run the tests"), &mut actions);
        assert_eq!(shell.suggestion_shown(), Some("Run the tests"));
        // Only while the box is empty.
        shell.composer.editor.insert("Also");
        assert_eq!(shell.suggestion_shown(), None);
        shell.composer.editor.take();
        assert_eq!(shell.suggestion_shown(), Some("Run the tests"));
        // Tab writes it in, to send or to change; it does not come back once the box is emptied.
        shell.take_suggestion();
        assert_eq!(shell.composer.editor.text(), "Run the tests");
        shell.composer.editor.take();
        assert_eq!(shell.suggestion_shown(), None);
        // A new turn makes the last guess stale.
        shell.agent_event(&session, guess("Commit it"), &mut actions);
        actions.clear();
        shell.send("Run them", false, Vec::new(), &mut actions);
        assert_eq!(shell.suggestion_shown(), None);
        assert!(!actions.iter().any(|a| matches!(a, Action::CloseLive(_))), "the same process goes on");
        // Turned off, what was guessed goes, and the next message starts a process that does not guess.
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.agent_event(&session, guess("Commit it"), &mut actions);
        shell.set_suggesting(false);
        assert_eq!(shell.suggestion_shown(), None);
        shell.agent_event(&session, guess("Push it"), &mut actions);
        assert_eq!(shell.suggestion_shown(), None, "the old process may still guess: it is not shown");
        actions.clear();
        shell.send("Commit it", false, Vec::new(), &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::CloseLive(closed) if *closed == session)));
    }

    /// Claude Code is missing; its installer is opened; the account says so
    /// until Claude Code is found, which the app looks for when the user
    /// comes back to the settings.
    #[test]
    fn an_opened_installer_is_waited_for_until_its_tool_is_found() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let claude = shell.config.connection(Connection::CLAUDE_AGENT).expect("the first account");
        shell.claude_info(&claude.id, Err(ClaudeError::NotFound));
        assert_eq!(shell.provider_detail(&claude), "Claude Code is not installed");
        shell.installing(Cli::Claude);
        assert_eq!(shell.provider_detail(&claude), INSTALLING);
        // Back in the settings, it is looked for again; found, the account just needs signing in.
        shell.modal = Some(Modal::Settings(Box::new(settings::Settings::new(settings::Tab::Providers))));
        let mut actions = Vec::new();
        shell.focused(&mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::ProbeClaude(asked) if asked.id == claude.id)));
        shell.claude_info(&claude.id, Ok(ClaudeInfo::default()));
        assert!(!shell.is_installing(Cli::Claude));
        assert_eq!(shell.provider_detail(&claude), "Not signed in");
    }

    /// A subagent left open in the conversation's place gives way to it
    /// when the user sends something: their message and the reply show.
    #[test]
    fn sending_goes_back_to_the_conversation() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: Some("Out of usage".into()) }, &mut actions);
        shell.thread_mut().expect("open").open_agent(Some("old-agent".into()));
        shell.send("continue", false, Vec::new(), &mut actions);
        assert_eq!(shell.thread().expect("open").sub, None, "a new turn");
        // Sent while the agent works, it waits in the tray, and the conversation shows too.
        shell.thread_mut().expect("open").open_agent(Some("old-agent".into()));
        shell.send("and the tests", false, Vec::new(), &mut actions);
        assert_eq!(shell.thread().expect("open").sub, None, "a follow-up");
    }

    /// A day's work in the open session, with how many tool calls its conversation shows.
    fn long_session() -> (Shell, usize) {
        let mut shell = super::snapshot::shell();
        super::perf::fill(&mut shell, super::perf::DAY);
        let thread = shell.thread().expect("an open session");
        let calls = |entry: &Entry| match entry {
            Entry::Reply(reply) => {
                reply.blocks.iter().filter(|block| matches!(block, atroxabot_core::Block::Tool(_))).count()
            }
            _ => 0,
        };
        let calls = thread.session.entries.iter().map(calls).sum();
        (shell, calls)
    }

    #[test]
    fn only_what_is_in_view_of_a_long_conversation_is_worked_on() {
        let (mut shell, calls) = long_session();
        let mut ui = Ui::default();
        (ui.focused, ui.mouse) = (true, (-1.0, -1.0));
        // Opened, it is shown at its end; the rest is measured in the frames that follow.
        paints(&mut shell, &mut ui, 3);
        assert_eq!(shell.thread().and_then(Thread::progress), Some(1.0), "it opens at its end");
        paints(&mut shell, &mut ui, 400);
        let thread = shell.thread().expect("an open session");
        assert!(thread.measured(), "all of it is measured in the end");
        assert_eq!(thread.progress(), Some(1.0), "and it stayed at its end meanwhile");
        let read = thread.rows_read();
        assert!(calls > 300 && read < calls / 8, "{read} of {calls} tool calls were read: only those in view");
        // Scrolled to its start, the first calls come into view and are read, the last no more.
        ui.mouse = (800.0, 400.0);
        for _ in 0..200 {
            ui.scroll = -4000.0;
            paints(&mut shell, &mut ui, 1);
        }
        let thread = shell.thread().expect("an open session");
        assert!(thread.progress().is_some_and(|progress| progress < 0.01), "{:?}", thread.progress());
        assert!(thread.rows_read() > read && thread.rows_read() < calls, "{} of {calls}", thread.rows_read());
    }

    #[test]
    fn what_is_looked_at_stays_put_while_what_is_above_it_is_measured_again() {
        let (mut shell, _) = long_session();
        let mut ui = Ui::default();
        (ui.focused, ui.mouse) = (true, (800.0, 400.0));
        paints(&mut shell, &mut ui, 400);
        // Scrolled up into the middle of it.
        ui.scroll = -9000.0;
        paints(&mut shell, &mut ui, 200);
        let thread = shell.thread().expect("an open session");
        let entries = thread.session.entries.len();
        // The entry that lies across the top of the view.
        let across = (0..entries).rev().find(|index| thread.top_of(*index) <= 0.0).expect("an entry at the top");
        assert!(across > 3 && across + 3 < entries, "in the middle: {across} of {entries}");
        let top = thread.top_of(across);
        // The window is made narrower: every entry is as tall as its words wrap now. What is in view
        // is laid out at once, the rest over the frames that follow, and nothing in view moves.
        for frame in 0..400 {
            paints_at(&mut shell, &mut ui, (900.0, 900.0), 1);
            let now = shell.thread().expect("an open session").top_of(across);
            assert!((now - top).abs() < 0.5, "frame {frame}: it moved from {top} to {now}");
        }
        assert!(shell.thread().is_some_and(Thread::measured));
    }

    #[test]
    fn words_are_found_in_the_conversation_and_brought_into_view() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        shell.find();
        assert!(!shell.finding(), "nothing is open to look through");
        let session = working(&mut shell, &mut actions);
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        for n in 0..80 {
            let said = format!("Finding {n}: the **Parser** reads this part well enough.\n\n");
            shell.agent_event(&session, AgentEvent::Text(said), &mut actions);
        }
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        let mut ui = Ui::default();
        paints(&mut shell, &mut ui, 2);
        let progress = |shell: &Shell| shell.thread().and_then(Thread::progress).expect("it scrolls");
        let found = |shell: &Shell| shell.thread().and_then(|thread| thread.find.as_ref()).map(find::Find::total);
        assert!((progress(&shell) - 1.0).abs() < 0.001, "it opens at its end");

        // Ctrl+F gives the bar the keyboard; what is typed there is found whatever its case.
        shell.find();
        assert!(shell.finding());
        let typed = |shell: &mut Shell, words: &str| {
            let find = shell.thread_mut().and_then(|thread| thread.find.as_mut()).expect("open");
            find.editor.take();
            find.editor.insert(words);
        };
        typed(&mut shell, "FINDING 3:");
        paints(&mut shell, &mut ui, 60);
        assert_eq!(found(&shell), Some(1));
        assert!(progress(&shell) < 0.2, "the view went up to it: {}", progress(&shell));
        // Every place is counted; the one before the first is the last.
        typed(&mut shell, "parser");
        paints(&mut shell, &mut ui, 2);
        assert_eq!(found(&shell), Some(80));
        shell.thread_mut().and_then(|thread| thread.find.as_mut()).expect("open").step(true);
        paints(&mut shell, &mut ui, 60);
        assert!(progress(&shell) > 0.8, "the last one is near the end: {}", progress(&shell));
        // The bar stays while the user reads on.
        assert!(shell.thread().is_some_and(|thread| thread.find.is_some()));

        // Found by the search window in the message as it was written (Markdown's marks are not shown):
        // the conversation opens at that message, and the keyboard stays with the message box.
        shell.thread_mut().expect("open").open_find("the **parser** reads", false, true);
        paints(&mut shell, &mut ui, 60);
        assert_eq!(found(&shell), Some(0));
        assert!(!shell.finding());
        assert!(progress(&shell) < 0.2, "at the message that holds it: {}", progress(&shell));
        // Another session has no bar of this one's.
        shell.new_session();
        assert!(!shell.finding() && shell.thread().is_none());
    }

    /// A subagent opened after it finished shows its end, as the conversation does.
    #[test]
    fn an_opened_subagent_shows_its_end() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        let input =
            serde_json::json!({ "description": "Look around", "prompt": "Read it all", "subagent_type": "Explore" });
        let call = atroxabot_core::ToolUse {
            id: "a1".into(),
            name: "Agent".into(),
            input: input.to_string(),
            ..atroxabot_core::ToolUse::default()
        };
        shell.agent_event(&session, AgentEvent::ToolCall(call), &mut actions);
        for n in 0..80 {
            let said = AgentEvent::Text(format!(
                "Finding {n}: the parser reads this part well enough.

"
            ));
            shell.agent_event(&session, AgentEvent::Sub { parent: "a1".into(), event: Box::new(said) }, &mut actions);
        }
        let done = AgentEvent::ToolResult { id: "a1".into(), output: "Done".into(), is_error: false };
        shell.agent_event(&session, done, &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.thread_mut().expect("open").open_agent(Some("a1".into()));
        let mut ui = Ui::default();
        paint(&mut shell, &mut ui);
        paint(&mut shell, &mut ui);
        assert_eq!(shell.thread().expect("open").sub_progress(), Some(1.0), "at its end, not its start");
    }

    /// A command the turn left running ends after the turn: its result goes into the reply that holds it,
    /// which is saved, and nothing starts that a Stop would have to end.
    #[test]
    fn a_result_after_the_turn_is_kept_and_starts_nothing() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        let call = atroxabot_core::ToolUse {
            id: "build".into(),
            name: "Bash".into(),
            input: serde_json::json!({ "command": "build.ps1" }).to_string(),
            ..atroxabot_core::ToolUse::default()
        };
        shell.agent_event(&session, AgentEvent::ToolCall(call), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        actions.clear();
        let built = AgentEvent::ToolResult { id: "build".into(), output: "Built.".into(), is_error: false };
        shell.agent_event(&session, built, &mut actions);
        let thread = shell.thread_mut().expect("open");
        assert!(!thread.busy, "no turn began");
        let output = thread.session.find_tool("build").and_then(|call| call.output.clone());
        assert_eq!(output.as_deref(), Some("Built."));
        assert!(actions.iter().any(|action| matches!(action, Action::SaveSession(_))), "kept on disk");
    }

    /// Stop always ends a turn. Asked once, its engine is told; pressed again at once (a double click, a
    /// key held) nothing more happens. Pressed again when the engine had its time and said nothing, the
    /// turn ends in the app: its engine is let go before anything else, what it wrote stays, what it ran in
    /// the background is said to be gone, and what was typed meanwhile is sent as the next message.
    #[test]
    fn stop_pressed_again_ends_the_turn_here() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        shell.agent_event(&session, AgentEvent::Text("Half a".into()), &mut actions);
        let build = AgentEvent::Background { id: "b1".into(), what: "cargo build".into(), ended: false };
        shell.agent_event(&session, build, &mut actions);
        let abandoned = |actions: &[Action]| actions.iter().any(|a| matches!(a, Action::Abandon(_)));

        actions.clear();
        shell.stop(&mut actions);
        assert!(matches!(&actions[..], [Action::Stop(stopped)] if *stopped == session));
        shell.stop(&mut actions);
        assert!(!abandoned(&actions) && !shell.stops_here(), "it has had no time to stop yet");
        assert!(shell.threads[&session].busy);
        shell.send("And then this", false, Vec::new(), &mut actions);

        // The engine says nothing for longer than stopping may take.
        shell.threads.get_mut(&session).unwrap().stop_asked = Instant::now().checked_sub(STOP_PATIENCE);
        assert!(shell.stops_here());
        actions.clear();
        shell.stop(&mut actions);
        assert!(matches!(&actions[0], Action::Abandon(gone) if *gone == session), "let go before anything else");
        assert!(told(&actions).is_empty(), "no news to who asked for it");
        assert!(actions.iter().any(|a| matches!(a, Action::Send { text, .. } if text == "And then this")));
        let thread = &shell.threads[&session];
        assert!(thread.busy && !thread.stopping && thread.stop_asked.is_none(), "the next message's turn runs");
        assert!(!shell.stops_here() && thread.background.is_empty());
        let half =
            |block: &atroxabot_core::Block| matches!(block, atroxabot_core::Block::Text { text } if text == "Half a");
        let kept = |entry: &atroxabot_core::Entry| matches!(entry, atroxabot_core::Entry::Reply(reply) if reply.blocks.iter().any(half));
        assert!(thread.session.entries.iter().any(kept), "what it wrote stays");

        // With nothing waiting the turn just ends, and the conversation says what went with the process.
        shell.threads.get_mut(&session).unwrap().stop_asked = None;
        let build = AgentEvent::Background { id: "b2".into(), what: "cargo test".into(), ended: false };
        shell.agent_event(&session, build, &mut actions);
        shell.stop(&mut actions);
        shell.threads.get_mut(&session).unwrap().stop_asked = Instant::now().checked_sub(STOP_PATIENCE);
        actions.clear();
        shell.stop(&mut actions);
        let thread = &shell.threads[&session];
        assert!(!thread.busy && !thread.live && !thread.stopping);
        let note = "A background task was stopped with the agent's process: cargo test";
        assert!(
            thread.session.entries.iter().any(|e| matches!(e, atroxabot_core::Entry::Note { text } if text == note))
        );
        assert!(
            matches!(actions.last(), Some(Action::SaveSession(saved)) if saved.entries.len() == thread.session.entries.len())
        );
        // Stop with nothing running does nothing.
        actions.clear();
        shell.stop(&mut actions);
        assert!(actions.is_empty());
    }

    /// What `actions` ask the system to tell the user: each notice's title and what it says.
    fn told(actions: &[Action]) -> Vec<(String, String)> {
        let said = |action: &Action| match action {
            Action::Notify(notice) => Some((notice.title.clone(), notice.body())),
            _ => None,
        };
        actions.iter().filter_map(said).collect()
    }

    /// Streamer mode changes what is drawn, at once and in what was laid out already; never the text.
    #[test]
    fn streamer_mode_hides_what_is_drawn_and_leaves_what_is_said() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        let said = "Mail somebody.with.a.long.name@example.com about it.";
        shell.agent_event(&session, AgentEvent::Text(said.into()), &mut actions);
        let fonts = crate::text::Fonts::load();
        let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
        let mut ui = Ui::default();
        let mut glyphs = |shell: &mut Shell| {
            let view = Rect::new(0.0, 0.0, 1440.0, 900.0);
            let mut instances = Vec::new();
            for _ in 0..2 {
                ui.begin(1.0, 1.0);
                let mut p =
                    Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, Scheme::Black.palette());
                shell.draw(&mut p, &mut ui, view, Scheme::Black, &mut Vec::new());
                ui.end();
            }
            // Those of the conversation: what the sidebar shows changes too.
            instances.iter().filter(|quad| (quad.params[3] - 1.0).abs() < 0.5 && quad.rect[0] > 400.0).count()
        };
        let open = glyphs(&mut shell);
        shell.toggle_streamer(&mut actions);
        assert!(actions.iter().any(|action| matches!(action, Action::SaveConfig)));
        let hidden = "somebody.with.a.long.name@example.com".len() - crate::veil::DOTS;
        assert_eq!(open - glyphs(&mut shell), hidden, "the address, laid out before, is dots now");
        let written = shell.thread().and_then(|thread| thread.session.entries.last().cloned());
        assert!(format!("{written:?}").contains(said), "the conversation itself is as it was");
        // What the system shows goes over the stream too: it quotes nothing.
        actions.clear();
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert_eq!(told(&actions), [("Scout is done".to_owned(), "Its reply is ready.".to_owned())]);
        shell.toggle_streamer(&mut actions);
        assert!(glyphs(&mut shell) >= open, "and it shows again");
    }

    #[test]
    fn the_user_is_told_what_happened_in_the_conversations_own_words() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        let title = shell.threads[&session].session.title.clone();
        assert!(!title.is_empty());
        let line = |text: &str| format!("{title}\n{text}");
        actions.clear();
        // What waits for the user: a yes or no, and an answer.
        let approval = atroxabot_core::Ask {
            id: "a1".into(),
            tool: "Bash".into(),
            summary: "cargo test".into(),
            ..Default::default()
        };
        let asked = serde_json::json!({ "questions": [{ "question": "Which format?", "options": [] }] });
        let question = atroxabot_core::Ask {
            id: "q1".into(),
            tool: question::TOOL.into(),
            input: asked.to_string(),
            ..Default::default()
        };
        shell.agent_event(&session, AgentEvent::Permission(approval), &mut actions);
        shell.agent_event(&session, AgentEvent::Permission(question), &mut actions);
        assert_eq!(
            told(&actions),
            [
                ("Scout asks for approval".to_owned(), line("Bash: cargo test")),
                ("Scout has a question".to_owned(), line("Which format?")),
            ]
        );
        // The end of a turn, in the reply's last words; a failed one, in the problem's.
        actions.clear();
        shell.agent_event(&session, AgentEvent::Text("All **green** now.".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert_eq!(told(&actions), [("Scout is done".to_owned(), line("All green now."))]);
        actions.clear();
        shell.send("Again", false, Vec::new(), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: Some("The API refused.".into()) }, &mut actions);
        assert_eq!(told(&actions), [("Scout ran into a problem".to_owned(), line("The API refused."))]);
        // A turn the user stopped is no news to them.
        actions.clear();
        shell.send("Once more", false, Vec::new(), &mut actions);
        shell.threads.get_mut(&session).unwrap().stopping = true;
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(told(&actions).is_empty());
    }

    #[test]
    fn the_settings_say_which_news_is_told_and_how_much_of_it() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        let turn = |shell: &mut Shell, problem: Option<&str>| {
            let mut actions = Vec::new();
            if !shell.threads[&session].busy {
                shell.send("Again", false, Vec::new(), &mut actions);
            }
            shell.agent_event(&session, AgentEvent::Text("Done.".into()), &mut actions);
            shell.agent_event(&session, AgentEvent::TurnEnded { problem: problem.map(str::to_owned) }, &mut actions);
            told(&actions)
        };
        // A turn shorter than the settings ask for ends without a word; a failure is told all the same.
        shell.config.notifications.longer_than = 3600;
        assert!(turn(&mut shell, None).is_empty());
        assert_eq!(turn(&mut shell, Some("It broke.")).len(), 1);
        // A kind that is off is not told.
        shell.config.notifications.longer_than = 0;
        shell.config.notifications.say("failed", false);
        assert!(turn(&mut shell, Some("It broke.")).is_empty());
        assert_eq!(turn(&mut shell, None).len(), 1);
        // Without what was said, a notice names the agent and the kind of news only.
        shell.config.notifications.hide_text = true;
        assert_eq!(turn(&mut shell, None), [("Scout is done".to_owned(), "Its reply is ready.".to_owned())]);
    }

    #[test]
    fn a_session_that_goes_on_with_what_was_sent_meanwhile_is_not_said_to_be_done() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        shell.send("And the docs too", false, Vec::new(), &mut actions);
        actions.clear();
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(shell.threads[&session].busy, "what was sent meanwhile is the next turn");
        assert!(told(&actions).is_empty());
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert_eq!(told(&actions).len(), 1, "the turn after which nothing waits is the one told");
    }

    /// Has the agent of `shell` (on a Claude account) answer "Fix the bug": the session's id.
    fn working(shell: &mut Shell, actions: &mut Vec<Action>) -> String {
        signed_in(shell);
        shell.send("Fix the bug", false, Vec::new(), actions);
        let session = shell.current.clone().expect("a session");
        shell.agent_event(&session, AgentEvent::Remote("r1".into()), actions);
        session
    }

    /// A reply of `model` ends, having used `usage`.
    fn replied(model: &str, usage: Usage) -> AgentEvent {
        AgentEvent::ReplyEnded {
            raw: Vec::new(),
            wire: atroxabot_core::Wire::default(),
            model: model.into(),
            usage,
            cost: 0.0,
            problem: String::new(),
        }
    }

    /// The side panel counts a turn while it works: a first turn that runs for an hour is not
    /// "nothing used" until it ends, and its end counts it once.
    #[test]
    fn a_turn_at_work_shows_what_it_used_so_far() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        let used = |shell: &Shell| {
            let thread = shell.thread().expect("open");
            let total = thread.total();
            (total.input, total.output, total.cached, thread.session.context_tokens())
        };
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        assert_eq!(used(&shell), (0, 0, 0, 0));
        let spent = |input, output| atroxabot_core::Spent {
            model: "opus".into(),
            usage: Usage {
                input_tokens: input,
                output_tokens: output,
                cached_tokens: input / 2,
                cache_write_tokens: 0,
            },
            cost: 0.0,
        };
        let so_far = |context, turn| AgentEvent::Spending { context: Usage::new(context, 40), turn: vec![turn] };
        shell.agent_event(&session, so_far(4_000, spent(4_000, 40)), &mut actions);
        assert_eq!(used(&shell), (4_000, 40, 2_000, 4_040));
        // A tool call between two requests changes what the replies hold, not what the turn used.
        shell.agent_event(&session, call("c1"), &mut actions);
        shell.agent_event(&session, result("c1"), &mut actions);
        shell.agent_event(&session, so_far(9_000, spent(13_000, 90)), &mut actions);
        assert_eq!(used(&shell), (13_000, 90, 6_500, 9_040));
        // The turn's end counts it for good: on its reply, and no more beside it.
        shell.agent_event(
            &session,
            AgentEvent::Spent { turn: vec![spent(14_000, 120)], total: Vec::new() },
            &mut actions,
        );
        shell.agent_event(&session, replied("opus", Usage::new(9_000, 120)), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert_eq!(used(&shell), (14_000, 120, 7_000, 9_120));
    }

    fn sent_texts(actions: &[Action]) -> Vec<String> {
        actions
            .iter()
            .filter_map(|a| if let Action::Send { text, .. } = a { Some(text.clone()) } else { None })
            .collect()
    }

    fn handed(actions: &[Action]) -> Vec<String> {
        actions
            .iter()
            .filter_map(|a| if let Action::FollowUp { message, .. } = a { Some(message.text.clone()) } else { None })
            .collect()
    }

    fn call(id: &str) -> AgentEvent {
        AgentEvent::ToolCall(atroxabot_core::ToolUse { id: id.into(), name: "Bash".into(), ..Default::default() })
    }

    fn result(id: &str) -> AgentEvent {
        AgentEvent::ToolResult { id: id.into(), output: "ok".into(), is_error: false }
    }

    fn taken(shell: &Shell, session: &str, text: &str) -> AgentEvent {
        let id = shell.threads[session].follow_ups[0].message.id.clone();
        AgentEvent::FollowUp { id, text: text.into(), note: String::new(), files: Vec::new(), by: Sender::User }
    }

    #[test]
    fn a_message_sent_while_the_agent_works_is_read_at_its_next_step() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let session = working(&mut shell, &mut actions);
        actions.clear();
        // Written while it thinks: it waits, and nothing is started.
        shell.send("Also run the tests", false, Vec::new(), &mut actions);
        assert!(sent_texts(&actions).is_empty() && handed(&actions).is_empty());
        assert_eq!(shell.threads[&session].follow_ups.len(), 1);
        // Its tools run: the agent is handed it, to read once they are done.
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        shell.agent_event(&session, call("t1"), &mut actions);
        assert_eq!(handed(&actions), ["Also run the tests"]);
        actions.clear();
        shell.agent_event(&session, result("t1"), &mut actions);
        shell.agent_event(&session, call("t2"), &mut actions);
        assert!(handed(&actions).is_empty(), "handed over once");
        // Taken in: it leaves the line and stands in the conversation where the agent read it.
        let event = taken(&shell, &session, "Also run the tests");
        shell.agent_event(&session, event, &mut actions);
        let thread = &shell.threads[&session];
        assert!(thread.follow_ups.is_empty() && thread.busy);
        assert!(
            matches!(thread.session.entries.last(), Some(Entry::User { text, .. }) if text == "Also run the tests")
        );
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(sent_texts(&actions).is_empty() && !shell.threads[&session].busy);
    }

    /// The ids of the messages the engine was asked for back.
    fn asked_back(actions: &[Action]) -> Vec<String> {
        let id = |a: &Action| if let Action::TakeBack { id, .. } = a { Some(id.clone()) } else { None };
        actions.iter().filter_map(id).collect()
    }

    #[test]
    fn the_up_arrow_brings_back_what_waits_to_be_read() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let session = working(&mut shell, &mut actions);
        assert!(!shell.recall_waiting(&mut actions), "nothing waits: the arrow is for what was sent before");
        // Still the app's: the last one comes back at once, with its file, and the other waits on.
        shell.send("First", false, Vec::new(), &mut actions);
        shell.send("Second", false, vec!["C:\\shots\\a.png".into()], &mut actions);
        actions.clear();
        assert!(shell.recall_waiting(&mut actions));
        assert_eq!((shell.composer.editor.text(), shell.composer.files.len()), ("Second", 1));
        assert!(actions.is_empty() && shell.threads[&session].follow_ups.len() == 1);
        // With words in the box the arrow is the caret's.
        assert!(!shell.recall_waiting(&mut actions));
        drop(shell.take_draft());

        // Handed to the agent: it is asked for, once, and comes back when the engine says so.
        shell.agent_event(&session, call("t1"), &mut actions);
        actions.clear();
        assert!(shell.recall_waiting(&mut actions) && shell.recall_waiting(&mut actions));
        let [id] = &asked_back(&actions)[..] else { panic!("asked for once") };
        assert!(shell.composer.is_blank() && shell.threads[&session].follow_ups.len() == 1);
        shell.agent_event(&session, AgentEvent::Returned { id: id.clone(), back: true }, &mut actions);
        assert_eq!(shell.composer.editor.text(), "First");
        assert!(shell.threads[&session].follow_ups.is_empty() && shell.threads[&session].busy);

        // Read meanwhile: it stays the agent's, and the arrow is for earlier messages again.
        drop(shell.take_draft());
        shell.send("Third", false, Vec::new(), &mut actions);
        actions.clear();
        assert!(shell.recall_waiting(&mut actions));
        let id = asked_back(&actions).remove(0);
        shell.agent_event(&session, AgentEvent::Returned { id, back: false }, &mut actions);
        assert!(shell.composer.is_blank() && !shell.recall_waiting(&mut actions));
        let event = taken(&shell, &session, "Third");
        shell.agent_event(&session, event, &mut actions);
        assert!(shell.threads[&session].follow_ups.is_empty());
    }

    #[test]
    fn a_message_asked_for_back_is_never_sent_as_well() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let session = working(&mut shell, &mut actions);
        shell.agent_event(&session, call("t1"), &mut actions);
        // The turn ends before the engine answers: the message is the user's again, and its late answer is nothing.
        shell.send("Wrong", false, Vec::new(), &mut actions);
        actions.clear();
        assert!(shell.recall_waiting(&mut actions));
        let id = asked_back(&actions).remove(0);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.agent_event(&session, AgentEvent::Returned { id, back: true }, &mut actions);
        assert_eq!(shell.composer.editor.text(), "Wrong");
        assert!(sent_texts(&actions).is_empty() && !shell.threads[&session].busy);

        // Claude Code was to answer it next: it is back, so that turn never comes.
        drop(shell.take_draft());
        shell.send("Go", false, Vec::new(), &mut actions);
        shell.agent_event(&session, call("t2"), &mut actions);
        shell.send("Wrong too", false, Vec::new(), &mut actions);
        actions.clear();
        assert!(shell.recall_waiting(&mut actions));
        let id = asked_back(&actions).remove(0);
        shell.agent_event(&session, AgentEvent::Queued(1), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(shell.threads[&session].busy && shell.composer.is_blank());
        shell.agent_event(&session, AgentEvent::Returned { id, back: true }, &mut actions);
        assert!(!shell.threads[&session].busy, "nothing is to come");
        assert_eq!(shell.composer.editor.text(), "Wrong too");
        assert!(sent_texts(&actions).is_empty());
    }

    #[test]
    fn what_was_not_read_goes_next_or_back_to_the_message_box() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let session = working(&mut shell, &mut actions);
        // The turn ends before a tool ran: what waits is the next message, two as one.
        shell.send("First", false, Vec::new(), &mut actions);
        shell.send("Second", false, vec!["C:\\shots\\a.png".into()], &mut actions);
        actions.clear();
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert_eq!(sent_texts(&actions), ["First\n\nSecond"]);
        assert!(shell.threads[&session].busy && shell.threads[&session].follow_ups.is_empty());
        let last = shell.threads[&session].session.entries.last();
        assert!(matches!(last, Some(Entry::User { files, .. }) if files.len() == 1));

        // Claude Code answers one it was handed after this turn: the agent stays at work for it.
        shell.agent_event(&session, call("t1"), &mut actions);
        shell.send("Then commit", false, Vec::new(), &mut actions);
        actions.clear();
        shell.agent_event(&session, AgentEvent::Queued(1), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(sent_texts(&actions).is_empty() && shell.threads[&session].busy, "not sent twice");
        let event = taken(&shell, &session, "Then commit");
        shell.agent_event(&session, event, &mut actions);
        assert!(shell.threads[&session].follow_ups.is_empty());

        // Stopped: one handed over and one still waiting both come back to be edited, and nothing runs.
        shell.agent_event(&session, call("t2"), &mut actions);
        shell.send("Use the other branch", false, Vec::new(), &mut actions);
        shell.agent_event(&session, result("t2"), &mut actions);
        shell.send("and rebase", false, Vec::new(), &mut actions);
        shell.composer.editor.insert("half-written");
        actions.clear();
        shell.stop(&mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::Stop(_))));
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: Some("aborted".into()) }, &mut actions);
        assert!(sent_texts(&actions).is_empty() && !shell.threads[&session].busy);
        assert_eq!(shell.composer.editor.text(), "Use the other branch\n\nand rebase\n\nhalf-written");
        assert!(shell.threads[&session].follow_ups.is_empty());
    }

    #[test]
    fn send_now_stops_the_step_and_the_agent_reads_it_at_once() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let session = working(&mut shell, &mut actions);
        shell.agent_event(&session, AgentEvent::Text("Thinking it over".into()), &mut actions);
        shell.send("Stop, use the other file", false, Vec::new(), &mut actions);
        actions.clear();
        shell.hurry(&session, &mut actions);
        assert_eq!(handed(&actions), ["Stop, use the other file"]);
        assert!(actions.iter().any(|a| matches!(a, Action::Interrupt(s) if *s == session)));
        assert!(!actions.iter().any(|a| matches!(a, Action::Stop(_))), "what was sent is kept");
        // Claude Code answers it right after the interrupted step.
        shell.agent_event(&session, AgentEvent::Queued(1), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: Some("aborted".into()) }, &mut actions);
        let thread = &shell.threads[&session];
        assert!(thread.busy && !thread.hurry && !thread.stopping);
        let reply =
            thread.session.entries.iter().rev().find_map(|e| if let Entry::Reply(r) = e { Some(r) } else { None });
        assert!(reply.is_some_and(|reply| reply.problem.is_empty()), "being stopped is no failure");

        // When the engine only stopped (an API turn), the shell sends it as the next message.
        let event = taken(&shell, &session, "Stop, use the other file");
        shell.agent_event(&session, event, &mut actions);
        shell.send("Quick", false, Vec::new(), &mut actions);
        shell.hurry(&session, &mut actions);
        actions.clear();
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert_eq!(sent_texts(&actions), ["Quick"], "a Claude account is not told: Claude Code marks it");
    }

    #[test]
    fn what_a_call_did_to_a_pull_request_shows_as_a_card() {
        use atroxabot_core::git::{Job, PullRequest, PullState, Report};
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        shell.set_folder("/work", &mut actions);
        let session = working(&mut shell, &mut actions);
        let ran = |shell: &mut Shell, id: &str, command: &str, printed: &str| {
            let mut actions = Vec::new();
            let input = serde_json::json!({ "command": command }).to_string();
            let call = atroxabot_core::ToolUse { id: id.into(), name: "Bash".into(), input, ..Default::default() };
            shell.agent_event(&session, AgentEvent::ToolCall(call), &mut actions);
            let result = AgentEvent::ToolResult { id: id.into(), output: printed.into(), is_error: false };
            shell.agent_event(&session, result, &mut actions);
        };
        ran(&mut shell, "a", "cargo test", "ok");
        ran(&mut shell, "b", "gh pr create --title 'Add forks'", "https://github.com/acme/rocket/pull/128\n");
        ran(&mut shell, "c", "gh pr merge --squash --delete-branch", "");
        ran(&mut shell, "d", "gh pr close 90", "");
        ran(&mut shell, "e", "gh pr merge --squash", "");
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);

        // Drawn, each call that did something to a pull request has a card; what a frame asks for is kept.
        let draw = |shell: &mut Shell| {
            let fonts = crate::text::Fonts::load();
            let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
            let (view, mut asked, mut ui) = (Rect::new(0.0, 0.0, 1440.0, 900.0), Vec::new(), Ui::default());
            for _ in 0..4 {
                let mut instances = Vec::new();
                ui.begin(0.016, 1.0);
                let mut p =
                    Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, Scheme::Black.palette());
                shell.draw(&mut p, &mut ui, view, Scheme::Black, &mut asked);
                ui.end();
            }
            asked
        };
        let asked = draw(&mut shell);
        let cards = shell.threads[&session].pull_cards();
        let shown: Vec<_> = cards.iter().map(|card| (card.state, card.number, card.title.as_str())).collect();
        let expected =
            [(PullState::Open, 128, "Add forks"), (PullState::Merged, 128, "Add forks"), (PullState::Closed, 90, "")];
        // The last merge named none with none open any more: no card says "a pull request was merged" of it.
        assert_eq!(shown, expected, "a merge that named none is of the one the conversation opened, if any is open");
        assert_eq!(cards[1].url, "https://github.com/acme/rocket/pull/128");
        // GitHub is asked once about the one the conversation does not know, from the session's folder.
        let lookups = |asked: &[Action]| -> Vec<(String, String)> {
            let named = |action: &Action| match action {
                Action::Git { folder, job: Job::PullNamed(named) } => Some((folder.clone(), named.clone())),
                _ => None,
            };
            asked.iter().filter_map(named).collect()
        };
        assert_eq!(lookups(&asked), [("/work".to_owned(), "90".to_owned())]);
        assert!(lookups(&draw(&mut shell)).is_empty(), "not again at every frame");
        let found = PullRequest {
            branch: "90".into(),
            number: 90,
            state: PullState::Closed,
            title: "Older work".into(),
            url: "https://github.com/acme/rocket/pull/90".into(),
        };
        shell.git_report("/work", Report::Named { named: "90".into(), pull: Some(found) });
        let closed = &shell.threads[&session].pull_cards()[2];
        assert_eq!((closed.title.as_str(), closed.repo.as_str(), closed.wants()), ("Older work", "acme/rocket", false));
        // The cards are read again (the entries moved): what GitHub said is kept, and not asked for again.
        shell.threads.get_mut(&session).unwrap().invalidate();
        assert!(lookups(&draw(&mut shell)).is_empty());
        let again = shell.threads[&session].pull_cards();
        assert_eq!(again.len(), 3);
        assert_eq!(
            (again[2].title.as_str(), again[2].url.as_str()),
            ("Older work", "https://github.com/acme/rocket/pull/90")
        );
        // Another repository's: its number is not asked about here, where it would be another pull request.
        ran(&mut shell, "f", "cd ../other && gh pr close 7", "");
        ran(&mut shell, "g", "gh pr close https://git.example.com/acme/rocket/pull/3", "");
        assert!(lookups(&draw(&mut shell)).is_empty(), "only this repository's, and only GitHub's own hosts");
        assert_eq!(shell.threads[&session].pull_cards().len(), 5);
        // Opened and merged by one command, which could not name what it had yet to open: one whole card.
        let page = "https://github.com/acme/rocket/pull/131";
        ran(&mut shell, "h", "gh pr create -t 'One go' | head -1; gh pr merge -s 2>&1 | tail -1", page);
        assert!(lookups(&draw(&mut shell)).is_empty(), "the call said all of it");
        let cards = shell.threads[&session].pull_cards();
        let last = cards.last().unwrap();
        assert_eq!((cards.len(), last.state, last.number, last.title.as_str()), (6, PullState::Merged, 131, "One go"));
        assert_eq!(last.url, page);
    }

    #[test]
    fn a_fork_is_a_session_of_its_own_that_goes_on_from_a_message() {
        let (mut shell, mut actions) = two_claude_accounts();
        let mut turn = |shell: &mut Shell, said: &str, answer: &str, mark: &str| {
            shell.send(said, false, Vec::new(), &mut actions);
            let session = shell.current.clone().unwrap();
            shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
            shell.agent_event(&session, AgentEvent::Text(answer.into()), &mut actions);
            shell.agent_event(&session, AgentEvent::Mark(mark.into()), &mut actions);
            shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
            session
        };
        let source = turn(&mut shell, "Hello", "Hi there.", "0a");
        turn(&mut shell, "Second", "Two.", "0b");
        let mut actions = Vec::new();

        // From the first reply: its own session, first in the list, saved, and the one it came from is left be.
        shell.fork(Cut::After(1), &mut actions);
        let fork = shell.current.clone().unwrap();
        assert!(fork != source && shell.sessions[0].id == fork && shell.sessions.len() == 2);
        assert!(actions.iter().any(|a| matches!(a, Action::SaveSession(saved) if saved.id == fork)));
        let kept = &shell.threads[&fork].session.entries;
        assert!(matches!(kept.as_slice(), [Entry::User { .. }, Entry::Reply(_), Entry::Note { .. }]), "{kept:?}");
        assert_eq!(shell.threads[&source].session.entries.len(), 4);
        // Claude Code is asked to copy its own conversation, cut after that reply: nothing is told again.
        actions.clear();
        shell.send("Another way", false, Vec::new(), &mut actions);
        let asked = actions.iter().find_map(|a| match a {
            Action::Send { text, session, .. } => Some((text.clone(), session.remote.clone(), session.fork.clone())),
            _ => None,
        });
        let cut = Some(atroxabot_core::Fork { at: "0a".into() });
        assert_eq!(asked, Some(("Another way".into(), "r1".into(), cut)));
        // The copy is the fork's own from then on.
        shell.agent_event(&fork, AgentEvent::Remote("r2".into()), &mut actions);
        shell.agent_event(&fork, AgentEvent::TurnEnded { problem: None }, &mut actions);
        let (forked, came_from) = (&shell.threads[&fork].session, &shell.threads[&source].session);
        assert_eq!((forked.remote.as_str(), &forked.fork, came_from.remote.as_str()), ("r2", &None, "r1"));

        // Before a message of the user's: that message is theirs to write again.
        shell.open_session(&source, &mut actions);
        shell.fork(Cut::Before(2), &mut actions);
        let again = shell.current.clone().unwrap();
        assert!(again != source && again != fork && shell.sessions.len() == 3);
        assert_eq!(shell.composer.editor.text(), "Second");
        assert_eq!(shell.threads[&again].session.entries.len(), 3);
        // Before the first one there is nothing to take along: it starts a session as any message does.
        shell.composer.editor.take();
        shell.open_session(&source, &mut actions);
        shell.fork(Cut::Before(0), &mut actions);
        assert!(shell.current.is_none() && shell.sessions.len() == 3);
        assert_eq!(shell.composer.editor.text(), "Hello");

        // An account that was never in the conversation is told what was said.
        shell.composer.editor.take();
        shell.open_session(&source, &mut actions);
        shell.choose(Menu::Provider, "work", &mut actions);
        shell.fork(Cut::After(1), &mut actions);
        actions.clear();
        shell.send("And you?", false, Vec::new(), &mut actions);
        let told = sent_to(&actions);
        assert_eq!(told, [("work".to_owned(), String::new(), true)]);
    }

    #[test]
    fn clear_empties_the_session_in_place() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let session = working(&mut shell, &mut actions);
        shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::Text("Found it.".into()), &mut actions);
        // Asked while it works: the turn stops first.
        actions.clear();
        shell.send("/clear", false, Vec::new(), &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::Stop(_))));
        assert!(!shell.threads[&session].session.entries.is_empty());
        actions.clear();
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        let thread = &shell.threads[&session];
        assert!(
            thread.session.entries.is_empty() && thread.session.remote.is_empty() && thread.session.title.is_empty()
        );
        assert_eq!((shell.current.as_deref(), shell.sessions.len()), (Some(session.as_str()), 1), "the same session");
        assert!(actions.iter().any(|a| matches!(a, Action::CloseLive(s) if *s == session)), "a fresh context");
        let saved =
            |a: &Action| matches!(a, Action::SaveSession(saved) if saved.id == session && saved.entries.is_empty());
        assert!(actions.iter().any(saved));
        // The next message starts the conversation over, in that session.
        actions.clear();
        shell.send("Hello again", false, Vec::new(), &mut actions);
        assert_eq!(sent_texts(&actions), ["Hello again"]);
        assert_eq!(shell.threads[&session].session.title, "Hello again");
    }

    #[test]
    fn an_api_session_is_summarised_by_the_app_and_takes_skills_by_name() {
        let mut config = Config::default();
        config.connections.push(Connection { id: "or".into(), kind: ConnectionKind::OpenAi, ..Connection::default() });
        let agent = Agent { connection: "or".into(), model: "deepseek-chat".into(), ..Agent::new("Scout") };
        let mut shell = Shell::new(config, vec![agent], Vec::new());
        shell.skills.installed.push(atroxabot_core::skills::Skill {
            name: "pdf".into(),
            description: "Read and fill PDF forms.\nMore.".into(),
            ..atroxabot_core::skills::Skill::default()
        });
        let mut actions = Vec::new();
        shell.send("/pdf fill the form", false, Vec::new(), &mut actions);
        let sent = actions.iter().find_map(|a| match a {
            Action::Send { session, .. } => session.entries.last().cloned(),
            _ => None,
        });
        assert!(
            matches!(&sent, Some(atroxabot_core::Entry::User { note, .. }) if note.contains("skill `pdf`")),
            "{sent:?}"
        );
        let session = shell.current.clone().expect("a session");
        shell.agent_event(&session, AgentEvent::Text("Filled.".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        actions.clear();
        shell.send("/compact", false, Vec::new(), &mut actions);
        assert!(matches!(&actions[..], [Action::Compact { .. }]), "no message is sent");
        let thread = &shell.threads[&session];
        assert!(thread.busy && thread.session.entries.len() == 2, "nothing joins the conversation");
        // The list a slash opens names both.
        shell.threads.get_mut(&session).unwrap().busy = false;
        shell.composer.editor.insert("/");
        let listed: Vec<String> = shell.slash_matches().into_iter().map(|(name, _)| name).collect();
        assert!(listed.contains(&"compact".to_owned()) && listed.contains(&"pdf".to_owned()), "{listed:?}");
    }

    #[test]
    fn clear_keeps_a_title_the_user_gave() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let session = working(&mut shell, &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        let mut editor = Editor::default();
        editor.insert("Parser work");
        shell.renaming = Some(editor);
        shell.finish_rename(true, &mut actions);
        actions.clear();
        shell.send("/clear", false, Vec::new(), &mut actions);
        let cleared = &shell.threads[&session].session;
        assert!(cleared.entries.is_empty());
        assert_eq!((cleared.title.as_str(), cleared.named), ("Parser work", true));
        assert_eq!(shell.sessions[0].title, "Parser work", "the sidebar keeps it too");
        let saved = |a: &Action| matches!(a, Action::SaveSession(saved) if saved.title == "Parser work" && saved.named);
        assert!(actions.iter().any(saved));
        // The next message does not rename it.
        shell.send("Something else", false, Vec::new(), &mut actions);
        assert_eq!(shell.threads[&session].session.title, "Parser work");
    }

    /// Two Claude accounts, both signed in, and one agent on the first.
    fn two_claude_accounts() -> (Shell, Vec<Action>) {
        let mut config = Config::default();
        config.connections.push(Connection {
            id: "work".into(),
            name: "Work".into(),
            config_dir: "/accounts/work".into(),
            ..Connection::claude_agent()
        });
        let mut shell = Shell::new(config, vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        signed_in(&mut shell);
        let mut info = ClaudeInfo::default();
        info.account.email = "me@work.example".into();
        shell.claude_info("work", Ok(info));
        (shell, actions)
    }

    /// Where each message sent went: the account, the Claude session it resumes, and whether it was a takeover.
    fn sent_to(actions: &[Action]) -> Vec<(String, String, bool)> {
        let sent = |action: &Action| match action {
            Action::Send { text, session, .. } => {
                Some((session.account.clone(), session.remote.clone(), text.contains("taking over")))
            }
            _ => None,
        };
        actions.iter().filter_map(sent).collect()
    }

    #[test]
    fn each_session_keeps_the_provider_it_was_left_on() {
        let (mut shell, mut actions) = two_claude_accounts();
        shell.send("One", false, Vec::new(), &mut actions);
        let first = shell.current.clone().unwrap();
        shell.agent_event(&first, AgentEvent::Remote("r1".into()), &mut actions);
        shell.agent_event(&first, AgentEvent::Text("Answer one.".into()), &mut actions);
        shell.agent_event(&first, AgentEvent::TurnEnded { problem: None }, &mut actions);

        // A second session is moved to the other account from its top bar.
        shell.new_session();
        shell.choose(Menu::Provider, "work", &mut actions);
        assert_eq!(shell.selected_agent().unwrap().connection, "work", "where its next sessions start");
        shell.send("Two", false, Vec::new(), &mut actions);
        let second = shell.current.clone().unwrap();
        shell.agent_event(&second, AgentEvent::Remote("r2".into()), &mut actions);
        shell.agent_event(&second, AgentEvent::TurnEnded { problem: None }, &mut actions);

        // The first is where it was left: the top bar, the panel and its next message say so.
        shell.open_session(&first, &mut actions);
        assert_eq!(shell.agent_in_use().unwrap().connection, Connection::CLAUDE_AGENT);
        assert_eq!(shell.limits_account().as_deref(), Some(Connection::CLAUDE_AGENT));
        actions.clear();
        shell.send("Three", false, Vec::new(), &mut actions);
        let resumed = (Connection::CLAUDE_AGENT.to_owned(), "r1".to_owned(), false);
        assert_eq!(sent_to(&actions), [resumed], "its own conversation, not a digest of it on another account");
        shell.agent_event(&first, AgentEvent::TurnEnded { problem: None }, &mut actions);

        // And so is the second.
        shell.open_session(&second, &mut actions);
        assert_eq!(shell.agent_in_use().unwrap().connection, "work");
        actions.clear();
        shell.send("Four", false, Vec::new(), &mut actions);
        assert_eq!(sent_to(&actions), [("work".to_owned(), "r2".to_owned(), false)]);
        shell.agent_event(&second, AgentEvent::TurnEnded { problem: None }, &mut actions);

        // Another provider in the agent's editor is for the sessions it starts next.
        let edited = Agent { connection: Connection::CLAUDE_AGENT.into(), ..shell.selected_agent().unwrap().clone() };
        shell.save_agent(edited, &mut actions);
        shell.open_session(&second, &mut actions);
        assert_eq!(shell.agent_in_use().unwrap().connection, "work");
        shell.new_session();
        assert_eq!(shell.agent_in_use().unwrap().connection, Connection::CLAUDE_AGENT);

        // A session whose provider was deleted thinks as its agent does.
        shell.config.connections.retain(|connection| connection.id != "work");
        shell.open_session(&second, &mut actions);
        assert_eq!(shell.agent_in_use().unwrap().connection, Connection::CLAUDE_AGENT);
    }

    #[test]
    fn an_account_takes_a_session_over_again_after_a_turn_elsewhere() {
        let (mut shell, mut actions) = two_claude_accounts();
        let api = Connection { id: "api".into(), kind: ConnectionKind::ClaudeApi, ..Connection::default() };
        shell.config.connections.push(api);
        shell.send("One", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::Text("Answer one.".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        // A turn through an API, which the account's own conversation never sees.
        shell.choose(Menu::Provider, "api", &mut actions);
        shell.send("Two", false, Vec::new(), &mut actions);
        assert_eq!(sent_to(&actions).len(), 2);
        shell.agent_event(&session, AgentEvent::Text("Answer two.".into()), &mut actions);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.choose(Menu::Provider, Connection::CLAUDE_AGENT, &mut actions);
        actions.clear();
        shell.send("Three", false, Vec::new(), &mut actions);
        let taken_over = (Connection::CLAUDE_AGENT.to_owned(), String::new(), true);
        assert_eq!(sent_to(&actions), [taken_over], "told what was said, not resumed where it missed a turn");
    }

    #[test]
    fn what_is_one_sessions_own_leaves_the_processes_of_the_others_be() {
        let (mut shell, mut actions) = two_claude_accounts();
        let mut idle = |shell: &mut Shell, remote: &str| {
            shell.new_session();
            shell.send("Go", false, Vec::new(), &mut actions);
            let session = shell.current.clone().unwrap();
            shell.agent_event(&session, AgentEvent::Remote(remote.into()), &mut actions);
            shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
            session
        };
        let (other, open) = (idle(&mut shell, "r1"), idle(&mut shell, "r2"));
        let closed = |actions: &[Action]| -> Vec<String> {
            let closed = |action: &Action| match action {
                Action::CloseLive(session) => Some(session.clone()),
                _ => None,
            };
            actions.iter().filter_map(closed).collect()
        };
        // Another folder: the open session's process runs in the one it was started in.
        let mut actions = Vec::new();
        shell.set_folder("/tmp/elsewhere", &mut actions);
        assert_eq!(closed(&actions), std::slice::from_ref(&open));
        assert!(shell.threads[&other].live && !shell.threads[&open].live);
        assert_eq!(shell.selected_agent().unwrap().workdir, "/tmp/elsewhere", "where its next sessions start");
        // Another provider: the same.
        shell.send("Go on", false, Vec::new(), &mut actions);
        shell.agent_event(&open, AgentEvent::TurnEnded { problem: None }, &mut actions);
        actions.clear();
        shell.choose(Menu::Provider, "work", &mut actions);
        assert_eq!(closed(&actions), std::slice::from_ref(&open));
        assert!(shell.threads[&other].live && !shell.threads[&open].live);
        // The agent's own settings are those of every session of it.
        let edited = Agent { instructions: "Be brief.".into(), ..shell.selected_agent().unwrap().clone() };
        actions.clear();
        shell.save_agent(edited, &mut actions);
        assert!(closed(&actions).contains(&other));
    }

    #[test]
    fn every_message_sent_while_a_turn_stops_goes_after_it() {
        let (mut shell, mut actions) = two_claude_accounts();
        shell.send("One", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        shell.stop(&mut actions);
        shell.send("Two", false, Vec::new(), &mut actions);
        shell.send("Three", false, Vec::new(), &mut actions);
        actions.clear();
        // Another session is open as the turn ends: they go all the same, the second as the agent works again.
        shell.new_session();
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::Send { text, .. } if text.ends_with("Two"))));
        assert_eq!(shell.threads[&session].follow_ups[0].message.text, "Three");
        // Stopped once more, what was typed since the first time is back in the message box, for the user to send.
        shell.open_session(&session, &mut actions);
        shell.threads.get_mut(&session).unwrap().follow_ups.clear();
        shell.stop(&mut actions);
        shell.send("Four", false, Vec::new(), &mut actions);
        shell.send("Five", false, Vec::new(), &mut actions);
        shell.stop(&mut actions);
        assert_eq!(shell.composer.editor.text(), "Four\n\nFive");
        assert!(shell.threads[&session].queued.is_empty());
        // The agent's process going away ends the turn as well.
        shell.send("Six", false, Vec::new(), &mut actions);
        actions.clear();
        shell.agent_event(&session, AgentEvent::Disconnected(None), &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::Send { text, .. } if text.ends_with("Six"))));
    }

    #[test]
    fn a_message_that_cannot_go_is_back_in_the_message_box() {
        let (mut shell, mut actions) = two_claude_accounts();
        shell.send("Hello", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        shell.claude_info(Connection::CLAUDE_AGENT, Ok(ClaudeInfo::default()));
        actions.clear();
        shell.send("And now?", false, vec!["/tmp/a.txt".into()], &mut actions);
        assert!(!actions.iter().any(|a| matches!(a, Action::Send { .. })) && !shell.notices.is_empty());
        assert_eq!(shell.composer.editor.take(), "And now?");
        assert_eq!(std::mem::take(&mut shell.composer.files), ["/tmp/a.txt"]);
        // Nor is the first message of a session that never came to be.
        shell.new_session();
        shell.show_draft();
        shell.send("A new one", false, Vec::new(), &mut actions);
        assert!(shell.current.is_none() && shell.composer.editor.text() == "A new one");
    }

    #[test]
    fn an_account_added_is_asked_about_once_the_user_is_back_from_signing_in() {
        let (mut shell, mut actions) = two_claude_accounts();
        shell.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::Providers))));
        let added = [Connection::codex_account("Codex"), Connection::claude_account("More")].map(Result::unwrap);
        for account in &added {
            shell.signing_in(account);
            shell.config.connections.push(account.clone());
            assert_eq!(shell.provider_detail(account), "Checking…");
        }
        actions.clear();
        shell.focused(&mut actions);
        let [codex, claude] = &added;
        assert!(actions.iter().any(|a| matches!(a, Action::ProbeCodex(asked) if asked.id == codex.id)));
        assert!(actions.iter().any(|a| matches!(a, Action::ProbeClaude(asked) if asked.id == claude.id)));
    }

    #[test]
    fn a_quick_model_is_one_that_is_called_so() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let router = Connection { id: "router".into(), kind: ConnectionKind::OpenAi, ..Connection::default() };
        for (offered, quick) in [
            (&["google/gemini-3-pro", "openai/gpt-6-mini"][..], "openai/gpt-6-mini"),
            (&["google/gemini-3-pro", "google/gemini-3-flash"], "google/gemini-3-flash"),
            (&["google/gemini-3-flash", "google/Gemini-3-Flash-Lite"], "google/Gemini-3-Flash-Lite"),
            (&["google/gemini-3-pro", "glm-6"], "google/gemini-3-pro"),
        ] {
            let models = offered.iter().map(|id| Model { id: (*id).into(), ..Model::default() }).collect();
            shell.models.insert("router".into(), Models::Ready(models));
            assert_eq!(shell.quick_model(&router), quick);
        }
    }

    #[test]
    fn what_is_sent_while_a_session_is_read_waits_for_its_messages() {
        let (mut shell, mut actions) = two_claude_accounts();
        // A saved session with a history, left on the other account with a model of its own.
        let mut saved = Session::new(&shell.agents[0].id);
        saved.title = "Old work".into();
        saved.prompt("Earlier question", "");
        (saved.remote, saved.account) = ("r9".into(), "work".into());
        (saved.provider, saved.model, saved.effort) = ("work".into(), "opus".into(), "high".into());
        shell.sessions.insert(0, saved.summary());
        actions.clear();
        shell.open_session(&saved.id, &mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::LoadSession(id) if *id == saved.id)));

        // It shows what it was left with at once, not its agent's own.
        let agent = shell.agent_in_use().unwrap();
        assert_eq!((agent.connection.as_str(), agent.model.as_str(), agent.effort.as_str()), ("work", "opus", "high"));

        // Nothing of it is saved before its messages are in: not a message, a title, a folder or a model.
        actions.clear();
        shell.send("Quick question", false, Vec::new(), &mut actions);
        shell.renaming = Some(Editor::default());
        if let Some(editor) = &mut shell.renaming {
            editor.insert("Renamed");
        }
        shell.finish_rename(true, &mut actions);
        shell.set_folder("/tmp/elsewhere", &mut actions);
        shell.toggle_worktree(&mut actions);
        shell.choose(Menu::Model, "fable", &mut actions);
        shell.choose(Menu::Provider, Connection::CLAUDE_AGENT, &mut actions);
        assert!(!actions.iter().any(|a| matches!(a, Action::SaveSession(_) | Action::Send { .. })));
        assert_eq!(shell.selected_agent().unwrap().connection, Connection::CLAUDE_AGENT, "nor is its agent changed");

        // The file is read: the message goes, after everything that was said.
        shell.session_loaded(&saved.id, Ok(saved.clone()), &mut actions);
        let sent = actions.iter().find_map(|a| match a {
            Action::Send { session, text, agent, .. } => Some((session.clone(), text.clone(), agent.model.clone())),
            _ => None,
        });
        let (session, text, model) = sent.expect("the message goes");
        assert_eq!((text.as_str(), model.as_str()), ("Quick question", "opus"));
        assert_eq!((session.entries.len(), session.remote.as_str(), session.title.as_str()), (2, "r9", "Old work"));
        assert!(matches!(&session.entries[1], Entry::User { text, .. } if text == "Quick question"));

        // One that cannot be read gives the message back.
        let mut lost = Session::new(&shell.agents[0].id);
        lost.title = "Gone".into();
        shell.sessions.insert(0, lost.summary());
        shell.open_session(&lost.id, &mut actions);
        shell.send("Are you there?", false, Vec::new(), &mut actions);
        shell.send("Hello?", false, Vec::new(), &mut actions);
        let failed = || Err(Error::Io(std::io::Error::other("unreadable")));
        shell.session_loaded(&lost.id, failed(), &mut actions);
        assert!(shell.current.is_none() && shell.composer.editor.take() == "Are you there?\n\nHello?");
        // Looked away from meanwhile, it is there when the user comes back to the session.
        shell.open_session(&lost.id, &mut actions);
        shell.send("Still there?", false, Vec::new(), &mut actions);
        shell.open_session(&saved.id, &mut actions);
        shell.session_loaded(&lost.id, failed(), &mut actions);
        assert!(shell.composer.editor.text().is_empty());
        shell.open_session(&lost.id, &mut actions);
        shell.show_draft();
        assert_eq!(shell.composer.editor.text(), "Still there?");
    }

    #[test]
    fn usage_is_logged_under_the_provider_the_turn_ran_on() {
        let (mut shell, mut actions) = two_claude_accounts();
        shell.send("One", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        shell.agent_event(&session, AgentEvent::Remote("r1".into()), &mut actions);
        // Its provider is swapped while the turn runs: what the turn uses is still the first account's.
        shell.choose(Menu::Provider, "work", &mut actions);
        actions.clear();
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        shell.agent_event(&session, replied("claude-opus-5-5", Usage::new(1_200, 40)), &mut actions);
        let logged: Vec<_> =
            actions.iter().filter_map(|a| if let Action::LogUsage(record) = a { Some(record) } else { None }).collect();
        assert_eq!(logged.len(), 1);
        assert_eq!(
            (logged[0].provider.as_str(), logged[0].provider_name.as_str()),
            (Connection::CLAUDE_AGENT, "Claude")
        );
    }

    #[test]
    fn the_plan_usage_is_of_the_account_the_top_bar_names() {
        let (mut shell, mut actions) = two_claude_accounts();
        shell.send("Hello", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        assert_eq!(shell.limits_account().as_deref(), Some(Connection::CLAUDE_AGENT));

        // Switched while the reply runs: the panel follows at once, before any message goes to it.
        actions.clear();
        shell.choose(Menu::Provider, "work", &mut actions);
        assert_eq!(shell.limits_account().as_deref(), Some("work"));
        assert!(!actions.iter().any(|a| matches!(a, Action::CloseLive(_))), "a busy session's process may finish");
        // What the running reply reports is still the first account's.
        let limits = Limits { at: 5, status: "allowed".into(), ..Limits::default() };
        shell.agent_event(&session, AgentEvent::Limits(limits), &mut actions);
        assert!(shell.limits.contains_key(Connection::CLAUDE_AGENT) && !shell.limits.contains_key("work"));
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);

        // The next message does not go to the process still on the first account.
        actions.clear();
        shell.send("And now?", false, Vec::new(), &mut actions);
        let closed = actions.iter().position(|a| matches!(a, Action::CloseLive(closed) if *closed == session));
        let sent = actions.iter().position(|a| matches!(a, Action::Send { .. }));
        assert!(matches!((closed, sent), (Some(closed), Some(sent)) if closed < sent), "closed, then sent");
        // On the same account it simply carries on.
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        actions.clear();
        shell.send("More", false, Vec::new(), &mut actions);
        assert!(!actions.iter().any(|a| matches!(a, Action::CloseLive(_))));
    }

    #[test]
    fn a_no_takes_what_is_written_as_its_reason() {
        use atroxabot_core::{Ask, ToolUse};
        let ask = |id: &str| AgentEvent::Permission(Ask { id: id.into(), tool: "Bash".into(), ..Ask::default() });
        let call =
            |id: &str| AgentEvent::ToolCall(ToolUse { id: id.into(), name: "Bash".into(), ..ToolUse::default() });
        let marked = |shell: &mut Shell, session: &str, id: &str| {
            shell.threads.get_mut(session).and_then(|t| t.session.find_tool(id)).is_some_and(|c| c.denied)
        };
        let denied = |actions: &[Action]| {
            actions.iter().find_map(|a| match a {
                Action::Decide { ask, verdict: Verdict::Deny(why), .. } => Some((ask.clone(), why.clone())),
                _ => None,
            })
        };
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let session = working(&mut shell, &mut actions);
        // Nothing is asked: a no answers nothing, and what is written stays.
        shell.composer.editor.insert("a thought");
        actions.clear();
        shell.deny(&mut actions);
        assert!(actions.is_empty() && shell.composer.editor.text() == "a thought");
        shell.composer.editor.take();

        // Nothing written: a bare no. The call it was about never ran, and says so.
        shell.agent_event(&session, call("t1"), &mut actions);
        let about = Ask { id: "a1".into(), tool: "Bash".into(), call: "t1".into(), ..Ask::default() };
        shell.agent_event(&session, AgentEvent::Permission(about), &mut actions);
        shell.deny(&mut actions);
        assert_eq!(denied(&actions), Some(("a1".into(), String::new())));
        assert!(marked(&mut shell, &session, "t1"), "not run");

        // What is written goes with it, without the space around it; the files stay for a message.
        shell.agent_event(&session, ask("a2"), &mut actions);
        shell.agent_event(&session, ask("a3"), &mut actions);
        shell.composer.editor.insert("  use pnpm, not npm\n");
        shell.composer.files.push("notes.md".into());
        actions.clear();
        shell.deny(&mut actions);
        assert_eq!(denied(&actions), Some(("a2".into(), "use pnpm, not npm".into())));
        assert!(shell.composer.editor.text().is_empty() && shell.composer.files.len() == 1);
        assert!(sent_texts(&actions).is_empty() && shell.threads[&session].follow_ups.is_empty());
        // The next one waits for its own answer: the reason went once.
        actions.clear();
        shell.deny(&mut actions);
        assert_eq!(denied(&actions), Some(("a3".into(), String::new())));
        assert!(shell.threads[&session].asks.is_empty());
    }

    /// A warning from an agent's process is told once a run, however many processes start and say it.
    #[test]
    fn a_warning_is_told_once() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        let session = working(&mut shell, &mut actions);
        let warning = || AgentEvent::Warning("Claude Code could not load the plugin lint@team.".into());
        shell.agent_event(&session, warning(), &mut actions);
        assert_eq!(shell.notices.len(), 1);
        shell.notices.clear();
        shell.agent_event(&session, warning(), &mut actions);
        assert!(shell.notices.is_empty(), "already told");
        assert!(shell.threads[&session].session.entries.iter().all(|e| !format!("{e:?}").contains("lint@team")));
    }

    /// Codex takes no words with a no: they follow it as a message.
    #[test]
    fn a_reason_reaches_codex_as_a_message() {
        use atroxabot_core::Ask;
        let (mut shell, mut actions) = on_codex();
        let account = shell.config.connections[0].clone();
        let CodexAccount::Ready(info) = shell.codex[&account.id].clone() else { panic!("known") };
        let info = CodexInfo { account: Some(atroxabot_codex_account("me@example.com", "plus")), ..*info };
        shell.codex_info(&account.id, Ok(info), &mut actions);
        shell.send("Install it", false, Vec::new(), &mut actions);
        let session = shell.current.clone().expect("a session");
        shell.agent_event(&session, AgentEvent::Remote("thread-1".into()), &mut actions);
        let ask = Ask { id: "a1".into(), tool: "shell".into(), ..Ask::default() };
        shell.agent_event(&session, AgentEvent::Permission(ask), &mut actions);
        shell.composer.editor.insert("use pnpm");
        actions.clear();
        shell.deny(&mut actions);
        let bare = |a: &Action| matches!(a, Action::Decide { verdict: Verdict::Deny(why), .. } if why.is_empty());
        assert!(actions.iter().any(bare));
        assert!(shell.composer.editor.text().is_empty());
        let waiting: Vec<_> = shell.threads[&session].follow_ups.iter().map(|m| m.message.text.clone()).collect();
        assert_eq!(waiting, ["use pnpm"], "read at its next step");
    }

    /// A shell whose one agent thinks through a Codex account that is signed in.
    fn on_codex() -> (Shell, Vec<Action>) {
        let account = Connection::codex("Codex");
        let agent = Agent { connection: account.id.clone(), ..Agent::new("Scout") };
        let mut config = Config::default();
        config.connections.push(account.clone());
        let mut shell = Shell::new(config, vec![agent], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::ProbeCodex(asked) if asked.id == account.id)));
        let model = |id: &str, default_effort: &str, is_default, hidden| atroxabot_core::CodexModel {
            id: id.into(),
            name: id.to_uppercase(),
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            default_effort: default_effort.into(),
            is_default,
            hidden,
            ..atroxabot_core::CodexModel::default()
        };
        let info = CodexInfo {
            version: "0.167.1".into(),
            models: vec![
                model("astra", "medium", false, false),
                model("sol", "low", true, false),
                model("old", "", false, true),
            ],
            requires_auth: true,
            ..CodexInfo::default()
        };
        shell.codex_info(&account.id, Ok(info), &mut actions);
        (shell, actions)
    }

    /// A Codex account guesses the next message when the app asks it to, which costs a request: it is
    /// asked after a turn that ended well, while the user is awaited and the plan has room, and never
    /// otherwise. The guess shows in the empty message box, and what it used is logged as no response.
    #[test]
    fn a_codex_account_is_asked_for_a_guess_only_when_one_would_be_used() {
        let (mut shell, mut actions) = on_codex();
        let account = shell.config.connections[0].clone();
        let CodexAccount::Ready(info) = shell.codex[&account.id].clone() else { panic!("known") };
        let info = CodexInfo { account: Some(atroxabot_codex_account("me@example.com", "plus")), ..*info };
        shell.codex_info(&account.id, Ok(info), &mut actions);
        let asked = |actions: &[Action]| actions.iter().filter(|a| matches!(a, Action::Suggest(_))).count();
        let begin = |shell: &mut Shell, actions: &mut Vec<Action>| {
            actions.clear();
            shell.send("Go on", false, Vec::new(), actions);
            let session = shell.current.clone().expect("a session");
            shell.agent_event(&session, AgentEvent::ReplyStarted, actions);
            session
        };
        let end = |problem: Option<&str>| AgentEvent::TurnEnded { problem: problem.map(str::to_owned) };

        let session = begin(&mut shell, &mut actions);
        shell.agent_event(&session, end(None), &mut actions);
        assert!(matches!(actions.last(), Some(Action::Suggest(of)) if *of == session), "asked last of all");
        actions.clear();
        let usage = Usage { input_tokens: 9000, output_tokens: 12, cached_tokens: 8800, cache_write_tokens: 0 };
        shell.agent_event(&session, AgentEvent::Guessed { model: "sol".into(), usage }, &mut actions);
        shell.agent_event(&session, AgentEvent::Suggestion("Run the tests".into()), &mut actions);
        assert_eq!(shell.suggestion_shown(), Some("Run the tests"));
        let logged: Vec<_> = actions
            .iter()
            .filter_map(|a| match a {
                Action::LogUsage(used) => Some((used.model.clone(), used.input, used.cached, used.output, used.part)),
                _ => None,
            })
            .collect();
        assert_eq!(logged, [("sol".to_owned(), 9000, 8800, 12, true)]);
        assert!(matches!(&actions[0], Action::LogUsage(used) if used.provider == account.id && used.prompts == 0));

        // A turn that failed, and one the user stopped, are not followed by a guess.
        let session = begin(&mut shell, &mut actions);
        assert_eq!(shell.suggestion_shown(), None, "a guess goes when the next turn starts");
        shell.agent_event(&session, end(Some("It broke.")), &mut actions);
        assert_eq!(asked(&actions), 0);
        let session = begin(&mut shell, &mut actions);
        shell.stop(&mut actions);
        shell.agent_event(&session, end(None), &mut actions);
        assert_eq!(asked(&actions), 0);
        // Nor is a turn after which the session goes straight on with what was sent meanwhile.
        let session = begin(&mut shell, &mut actions);
        shell.send("And the docs", false, Vec::new(), &mut actions);
        shell.agent_event(&session, end(None), &mut actions);
        assert!(shell.threads[&session].busy && asked(&actions) == 0);
        shell.agent_event(&session, end(None), &mut actions);
        assert_eq!(asked(&actions), 1, "its own end is");

        // The last tenth of a window is for the work; a window that has started over since is not full.
        let limits = |used: f64, resets: u64| {
            let window = LimitWindow { name: "five_hour".into(), used, resets, ..LimitWindow::default() };
            AgentEvent::Limits(Limits { status: "allowed".into(), windows: vec![window], ..Limits::default() })
        };
        let session = begin(&mut shell, &mut actions);
        shell.agent_event(&session, limits(0.93, unix_now() + 600), &mut actions);
        shell.agent_event(&session, end(None), &mut actions);
        assert_eq!(asked(&actions), 0);
        let session = begin(&mut shell, &mut actions);
        shell.agent_event(&session, limits(0.93, unix_now() - 5), &mut actions);
        shell.agent_event(&session, end(None), &mut actions);
        assert_eq!(asked(&actions), 1);

        // Switched off, nothing is asked, and it is off at once: no process has to start again for it.
        shell.set_suggesting(false);
        let session = begin(&mut shell, &mut actions);
        shell.agent_event(&session, end(None), &mut actions);
        assert_eq!(asked(&actions), 0);

        // Claude Code guesses by itself: it is never asked.
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let session = working(&mut shell, &mut actions);
        shell.agent_event(&session, end(None), &mut actions);
        assert_eq!(asked(&actions), 0);
    }

    #[test]
    fn a_codex_account_answers_with_its_own_models_once_signed_in() {
        let (mut shell, mut actions) = on_codex();
        let account = shell.config.connections[0].clone();
        // What Codex's own picker lists, its default first, each at the effort Codex gives it.
        let choices = shell.model_choices(&account);
        let listed: Vec<(&str, &str)> = choices.iter().map(|c| (c.value.as_str(), c.usual.as_str())).collect();
        assert_eq!(listed, [("sol", "low"), ("astra", "medium")]);
        assert_eq!(shell.provider_detail(&account), "Not signed in");
        // Signed out, a message does not go: a notice says where to sign in.
        actions.clear();
        shell.send("Hello", false, Vec::new(), &mut actions);
        assert!(!actions.iter().any(|a| matches!(a, Action::Send { .. })) && shell.current.is_none());
        assert!(shell.notices.last().is_some_and(|notice| notice.contains("is not signed in")));

        // Signed in (with where the plan's limits stand): it goes, with Codex's default model at its effort.
        let CodexAccount::Ready(info) = shell.codex[&account.id].clone() else { panic!("known") };
        let signed_in = atroxabot_codex_account("me@example.com", "plus");
        let window = atroxabot_core::CodexLimits::default();
        let info = CodexInfo { account: Some(signed_in), limits: Some(window), ..*info };
        shell.codex_info(&account.id, Ok(info), &mut actions);
        assert_eq!(shell.provider_detail(&account), "me@example.com · Plus");
        // On a stream the address stays off the screen; the plan still shows.
        shell.config.streamer = true;
        assert_eq!(shell.provider_detail(&account), "Signed in · Plus");
        self::signed_in(&mut shell);
        let claude = shell.config.connection(Connection::CLAUDE_AGENT).expect("built in");
        assert_eq!(shell.provider_detail(&claude), "Signed in");
        shell.config.streamer = false;
        assert_eq!(shell.provider_detail(&claude), "me@example.com");
        assert!(actions.iter().any(|a| matches!(a, Action::SaveLimits(kept) if kept.contains_key(&account.id))));
        assert_eq!(shell.limits_account().as_deref(), Some(account.id.as_str()), "the panel shows its plan");
        actions.clear();
        shell.send("Hello", false, Vec::new(), &mut actions);
        let sent = actions.iter().find_map(|a| match a {
            Action::Send { agent, connection, session, .. } => {
                Some((agent.model.clone(), agent.effort.clone(), connection.kind, session.account.clone()))
            }
            _ => None,
        });
        assert_eq!(sent, Some((String::new(), "low".into(), ConnectionKind::Codex, account.id.clone())));
        let session = shell.current.clone().unwrap();
        shell.agent_event(&session, AgentEvent::Remote("thread-1".into()), &mut actions);

        // A message sent while it works is handed over while its tools run, as with Claude.
        shell.send("Also the docs", false, Vec::new(), &mut actions);
        actions.clear();
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        shell.agent_event(&session, call("t1"), &mut actions);
        assert_eq!(handed(&actions), ["Also the docs"]);
        // "Send now" only stops the turn: Codex keeps nothing it was handed, so it goes as the next message.
        shell.send("Stop, the other file", false, Vec::new(), &mut actions);
        actions.clear();
        shell.hurry(&session, &mut actions);
        assert!(handed(&actions).is_empty() && actions.iter().any(|a| matches!(a, Action::Interrupt(_))));
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        let texts = sent_texts(&actions);
        assert_eq!(texts.len(), 1);
        assert!(texts[0].ends_with("Also the docs\n\nStop, the other file") && texts[0].contains("stopped you"));
        // `/compact` is Claude Code's: Codex summarises by itself, and is not sent the word.
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        actions.clear();
        shell.send("/compact", false, Vec::new(), &mut actions);
        assert!(sent_texts(&actions).is_empty());
    }

    /// A shell whose one agent thinks through an Antigravity account, and that account.
    fn on_antigravity() -> (Shell, Connection, Vec<Action>) {
        let account = Connection::antigravity("Antigravity");
        let agent = Agent { connection: account.id.clone(), ..Agent::new("Scout") };
        let mut config = Config::default();
        config.connections.push(account.clone());
        let mut shell = Shell::new(config, vec![agent], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        (shell, account, actions)
    }

    /// What Antigravity says of a signed-in account: two models, the second the one it picks.
    fn antigravity_offer() -> AcpInfo {
        let level = |id: &str| atroxabot_core::AcpEffort { id: id.into(), name: id.to_uppercase() };
        let model =
            |id: &str| atroxabot_core::AcpModel { id: id.into(), name: id.to_uppercase(), description: String::new() };
        AcpInfo {
            version: "1.5.12".into(),
            signed_in: true,
            catalog: atroxabot_core::AcpCatalog {
                models: vec![model("flash"), model("pro")],
                model: "pro".into(),
                efforts: vec![level("low"), level("high")],
                effort: "high".into(),
            },
            efforts: vec![("pro".into(), vec![level("low"), level("high")]), ("flash".into(), vec![level("low")])],
            commands: Vec::new(),
        }
    }

    #[test]
    fn an_antigravity_account_is_asked_once_and_answers_with_its_own_models() {
        let (mut shell, account, mut actions) = on_antigravity();
        // At the start what is kept of it is asked for, which starts nothing.
        let asked = |actions: &[Action], anew: bool| {
            let fits = |a: &Action| matches!(a, Action::ProbeAcp { connection, fresh } if connection.id == account.id && *fresh == anew);
            actions.iter().filter(|a| fits(a)).count()
        };
        assert_eq!((asked(&actions, false), asked(&actions, true)), (1, 0));
        assert_eq!(shell.standing(&account), Standing::Unknown);
        // Not installed: nothing goes, and its row offers the installer.
        shell.acp_info(&account.id, Err(AcpError::NotFound));
        assert_eq!(shell.standing(&account), Standing::Missing);
        shell.send("Hello", false, Vec::new(), &mut actions);
        assert!(!actions.iter().any(|a| matches!(a, Action::Send { .. })));
        assert!(shell.notices.iter().any(|notice| notice.contains("Antigravity is not installed")));

        // Back in the window with the settings open, it is looked for again, once however often.
        shell.modal = Some(Modal::Settings(Box::new(settings::Settings::new(settings::Tab::Providers))));
        actions.clear();
        shell.focused(&mut actions);
        shell.focused(&mut actions);
        assert_eq!(asked(&actions, true), 1, "starting it takes a while: one at a time");
        // Installed, and nobody signed in: it can sign in, and nothing goes yet.
        shell.acp_info(&account.id, Ok(AcpInfo { version: "1.5.12".into(), ..AcpInfo::default() }));
        assert_eq!(shell.standing(&account), Standing::SignedOut);
        assert_eq!(shell.provider_detail(&account), "Not signed in");
        actions.clear();
        shell.focused(&mut actions);
        assert_eq!(asked(&actions, true), 1, "signed in since, perhaps");
        // One that could not be asked is not offered a sign-in for it: only asking again helps.
        shell.acp_info(&account.id, Err(AcpError::NoInfo("it did not answer in time".into())));
        assert_eq!(shell.standing(&account), Standing::Unknown);
        shell.acp_info(&account.id, Ok(antigravity_offer()));
        assert_eq!(shell.standing(&account), Standing::SignedIn);
        actions.clear();
        shell.focused(&mut actions);
        assert_eq!(asked(&actions, true), 0, "signed in: nothing to ask");
        shell.modal = None;

        // Its own models, the one it picks by itself first, each with the levels it takes.
        let choices = shell.model_choices(&account);
        let listed: Vec<(&str, usize, &str)> =
            choices.iter().map(|choice| (choice.value.as_str(), choice.efforts.len(), choice.usual.as_str())).collect();
        assert_eq!(listed, [("pro", 2, "high"), ("flash", 1, "")]);
        // It goes with Antigravity's own choice of model, at the level that model is at.
        shell.send("Hello", false, Vec::new(), &mut actions);
        let sent = actions.iter().find_map(|a| match a {
            Action::Send { agent, connection, .. } => {
                Some((agent.model.clone(), agent.effort.clone(), connection.kind))
            }
            _ => None,
        });
        assert_eq!(sent, Some((String::new(), "high".into(), ConnectionKind::Antigravity)));
        // Its limits are asked of its own `/usage`, now that it is signed in.
        assert!(shell.can_check(&account));
        // The session that opens says what the account offers now: what is kept of it is read again,
        // which starts nothing.
        let session = shell.current.clone().unwrap();
        actions.clear();
        shell.agent_event(&session, AgentEvent::Remote("s1".into()), &mut actions);
        assert_eq!((asked(&actions, false), asked(&actions, true)), (1, 0));
        shell.acp_info(&account.id, Ok(antigravity_offer()));
        // "Send now" puts what waits into the turn that runs and stops nothing: Antigravity takes it at
        // once, and what the turn started (a build, another agent) goes on.
        shell.agent_event(&session, AgentEvent::Working, &mut actions);
        shell.agent_event(&session, AgentEvent::ReplyStarted, &mut actions);
        shell.send("use pnpm", false, Vec::new(), &mut actions);
        actions.clear();
        shell.hurry(&session, &mut actions);
        assert!(matches!(&actions[..], [Action::FollowUp { message, .. }] if message.text == "use pnpm"));
        assert!(!shell.threads[&session].stopping);
        shell.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut actions);
        // "Check again" starts it to ask anew.
        actions.clear();
        shell.read_anew(&account, &mut actions);
        assert_eq!(asked(&actions, true), 1);
        assert_eq!(shell.standing(&account), Standing::Unknown);
    }

    fn atroxabot_codex_account(email: &str, plan: &str) -> atroxabot_core::CodexAccount {
        atroxabot_core::CodexAccount { kind: "chatgpt".into(), email: email.into(), plan: plan.into() }
    }
}
